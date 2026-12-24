// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust and modified from XTulator (`XTulator/cpu/cpu.c`).
// Original work: Copyright (C) 2020 Mike Chambers (GPL-2.0-or-later).

use super::{
    cpu_state::{
        Cpu, TimingType, REG_AH, REG_AL, REG_AX, REG_BP, REG_BX, REG_CL, REG_CS, REG_CX, REG_DI,
        REG_DS, REG_DX, REG_ES, REG_SI, REG_SP, REG_SS, REP_NONE,
    },
    i286_types::{CpuFault, MSW_EM, MSW_MP, MSW_TS},
};
use crate::machine::data_bus::DataBus;

#[allow(non_snake_case)]
impl Cpu {
    pub fn x8082(&mut self, databus: &mut DataBus) {
        /* 80/82 GRP1 Eb Ib */
        self.mod_reg_rm(databus);
        let lhs = self.read_rm_8(databus, self.rm);
        let rhs = self.fetch_code_u8(databus);
        if self.faulted {
            return;
        }
        let res = match self.reg {
            0 => Some(self.alu_add8(lhs, rhs)),
            1 => Some(self.alu_or8(lhs, rhs)),
            2 => Some(self.alu_adc8(lhs, rhs)),
            3 => Some(self.alu_sbb8(lhs, rhs)),
            4 => Some(self.alu_and8(lhs, rhs)),
            5 => Some(self.alu_sub8(lhs, rhs)),
            6 => Some(self.alu_xor8(lhs, rhs)),
            7 => {
                self.flag_sub8(lhs, rhs);
                None
            }
            _ => None,
        };
        if let Some(res) = res {
            self.write_rm_8(databus, self.rm, res);
        }
        if self.mode == 0b11 {
            self.add_cycles_type(TimingType::AluRi8);
        } else if self.reg == 7 {
            self.add_cycles_type(TimingType::AluMi8Ro);
        } else {
            self.add_cycles_type(TimingType::AluMi8);
        }
    }
    pub fn x81(&mut self, databus: &mut DataBus) {
        /* 81 GRP1 Ev Iv */
        self.mod_reg_rm(databus);
        let lhs = self.read_rm_16(databus, self.rm);
        let rhs = self.fetch_code_u16(databus);
        if self.faulted {
            return;
        }
        let res = match self.reg {
            0 => Some(self.alu_add16(lhs, rhs)),
            1 => Some(self.alu_or16(lhs, rhs)),
            2 => Some(self.alu_adc16(lhs, rhs)),
            3 => Some(self.alu_sbb16(lhs, rhs)),
            4 => Some(self.alu_and16(lhs, rhs)),
            5 => Some(self.alu_sub16(lhs, rhs)),
            6 => Some(self.alu_xor16(lhs, rhs)),
            7 => {
                self.flag_sub16(lhs, rhs);
                None
            }
            _ => None,
        };
        if let Some(res) = res {
            self.write_rm_16(databus, self.rm, res);
        }
        if self.mode == 0b11 {
            self.add_cycles_type(TimingType::AluRi16);
        } else if self.reg == 7 {
            self.add_cycles_type(TimingType::AluMi16Ro);
        } else {
            self.add_cycles_type(TimingType::AluMi16);
        }
    }
    pub fn x83(&mut self, databus: &mut DataBus) {
        /* 83 GRP1 Ev Ib */
        self.mod_reg_rm(databus);
        let lhs = self.read_rm_16(databus, self.rm);
        let rhs_raw = self.fetch_code_u8(databus);
        if self.faulted {
            return;
        }
        let rhs = Self::sign_ext(rhs_raw) as u16;
        let res = match self.reg {
            0 => Some(self.alu_add16(lhs, rhs)),
            1 => Some(self.alu_or16(lhs, rhs)),
            2 => Some(self.alu_adc16(lhs, rhs)),
            3 => Some(self.alu_sbb16(lhs, rhs)),
            4 => Some(self.alu_and16(lhs, rhs)),
            5 => Some(self.alu_sub16(lhs, rhs)),
            6 => Some(self.alu_xor16(lhs, rhs)),
            7 => {
                self.flag_sub16(lhs, rhs);
                None
            }
            _ => None,
        };
        if let Some(res) = res {
            self.write_rm_16(databus, self.rm, res);
        }
        if self.mode == 0b11 {
            self.add_cycles_type(TimingType::AluR16i8);
        } else if self.reg == 7 {
            self.add_cycles_type(TimingType::AluM16i8Ro);
        } else {
            self.add_cycles_type(TimingType::AluM16i8);
        }
    }
    #[inline]
    pub fn x84(&mut self, databus: &mut DataBus) {
        /* 84 TEST Gb Eb */
        self.mod_reg_rm(databus);
        let oper2 = self.read_rm_8(databus, self.rm);
        if self.faulted {
            return;
        }
        let oper1 = self.modrm_reg_8(self.reg);
        self.flag_log8(oper1 & oper2);
        self.add_cycles_type_m(TimingType::AluRr8, TimingType::AluRm8);
    }
    #[inline]
    pub fn x85(&mut self, databus: &mut DataBus) {
        /* 85 TEST Gv Ev */
        self.mod_reg_rm(databus);
        let oper2 = self.read_rm_16(databus, self.rm);
        if self.faulted {
            return;
        }
        let oper1 = self.modrm_reg_16(self.reg);
        self.flag_log16(oper1 & oper2);
        self.add_cycles_type_m(TimingType::AluRr16, TimingType::AluRm16);
    }
    #[inline]
    pub fn x86(&mut self, databus: &mut DataBus) {
        /* 86 XCHG Gb Eb */
        self.mod_reg_rm(databus);
        let oper1 = self.modrm_reg_8(self.reg);
        let v = self.read_rm_8(databus, self.rm) as u16;
        if self.faulted {
            return;
        }
        self.write_rm_8(databus, self.rm, oper1);
        if !self.faulted {
            self.set_modrm_reg_8(self.reg, v);
        }
        self.add_cycles_type_m(TimingType::XchgRr8, TimingType::XchgRm8);
    }
    #[inline]
    pub fn x87(&mut self, databus: &mut DataBus) {
        /* 87 XCHG Gv Ev */
        self.mod_reg_rm(databus);
        let oper1 = self.modrm_reg_16(self.reg);
        let v = self.read_rm_16(databus, self.rm);
        if self.faulted {
            return;
        }
        self.write_rm_16(databus, self.rm, oper1);
        if !self.faulted {
            self.set_modrm_reg_16(self.reg, v);
        }
        self.add_cycles_type_m(TimingType::XchgRr16, TimingType::XchgRm16);
    }
    #[inline]
    pub fn x88(&mut self, databus: &mut DataBus) {
        /* 88 MOV Eb Gb */
        self.mod_reg_rm(databus);
        let v = self.modrm_reg_8(self.reg);
        self.write_rm_8(databus, self.rm, v);
        self.add_cycles_type_m(TimingType::MovRr8, TimingType::MovMr8);
    }
    #[inline]
    pub fn x89(&mut self, databus: &mut DataBus) {
        /* 89 MOV Ev Gv */
        self.mod_reg_rm(databus);
        let v = self.modrm_reg_16(self.reg);
        self.write_rm_16(databus, self.rm, v);
        self.add_cycles_type_m(TimingType::MovRr16, TimingType::MovMr16);
    }
    #[inline]
    pub fn x8A(&mut self, databus: &mut DataBus) {
        /* 8A MOV Gb Eb */
        self.mod_reg_rm(databus);
        let v = self.read_rm_8(databus, self.rm) as u16;
        self.set_modrm_reg_8(self.reg, v);
        self.add_cycles_type_m(TimingType::MovRr8, TimingType::MovRm8);
    }
    #[inline]
    pub fn x8B(&mut self, databus: &mut DataBus) {
        /* 8B MOV Gv Ev */
        self.mod_reg_rm(databus);
        let v = self.read_rm_16(databus, self.rm);
        self.set_modrm_reg_16(self.reg, v);
        self.add_cycles_type_m(TimingType::MovRr16, TimingType::MovRm16);
    }
    #[inline]
    pub fn x8C(&mut self, databus: &mut DataBus) {
        /* 8C MOV Ew Sw */
        self.mod_reg_rm(databus);
        if self.faulted {
            return;
        }
        if self.is_i286() && self.reg >= 4 {
            self.raise_fault(databus, CpuFault::ud());
            return;
        }
        let seg_id = self.reg & 0x03;
        let v = self.seg_reg(seg_id);
        self.write_rm_16(databus, self.rm, v);
        self.add_cycles_type_m(TimingType::MovRs, TimingType::MovMs);
    }
    #[inline]
    pub fn x8D(&mut self, databus: &mut DataBus) {
        /* 8D LEA Gv M */
        self.mod_reg_rm(databus);
        if self.faulted {
            return;
        }
        if self.is_i286() && self.mode == 3 {
            self.raise_fault(databus, CpuFault::ud());
            return;
        }
        let off = self.calc_ea_offset(self.rm);
        self.set_modrm_reg_16(self.reg, off);
        self.add_cycles_type(TimingType::Lea);
    }
    #[inline]
    pub fn x8E(&mut self, databus: &mut DataBus) {
        /* 8E MOV Sw Ew */
        self.mod_reg_rm(databus);
        if self.faulted {
            return;
        }
        if self.is_i286() && (self.reg == REG_CS as u8 || self.reg >= 4) {
            self.raise_fault(databus, CpuFault::ud());
            return;
        }
        let seg_id = (self.reg & 0x03) as usize;
        let v = self.read_rm_16(databus, self.rm);
        if self.faulted {
            return;
        }
        if self.is_i286() {
            if self.load_data_or_stack_seg(databus, seg_id, v) && seg_id == REG_SS {
                self.skip_intr = true;
            }
        } else {
            // `set_seg_regs` updates `seg_cache` and flushes prefetch when loading CS.
            self.set_seg_regs(seg_id, v);
            self.skip_intr = true;
        }
        self.add_cycles_type_m(TimingType::MovSr, TimingType::MovSm);
    }
    #[inline]
    pub fn x8F(&mut self, databus: &mut DataBus) {
        /* 8F POP Ev */
        self.mod_reg_rm(databus);
        if self.faulted {
            return;
        }
        if self.is_i286() && self.reg != 0 {
            self.raise_fault(databus, CpuFault::ud());
            return;
        }
        let v = self.pop(databus);
        if !self.faulted {
            self.write_rm_16(databus, self.rm, v);
        }
        self.add_cycles_type_m(TimingType::PopR16, TimingType::PopM16);
    }
    #[inline]
    pub fn x90(&mut self) {
        /* 90 NOP */
        self.add_cycles_type(TimingType::Nop);
    }
    #[inline]
    pub fn x98(&mut self) {
        /* 98 CBW */
        if self.reg8(REG_AL) & 0x80 == 0x80 {
            self.set_reg8(REG_AH, 0xFF);
        } else {
            self.set_reg8(REG_AH, 0);
        }
        self.add_cycles_type(TimingType::Cbw);
    }
    #[inline]
    pub fn x99(&mut self) {
        /* 99 CWD */
        if self.reg8(REG_AH) & 0x80 == 0x80 {
            self.regs[REG_DX] = 0xFFFF;
        } else {
            self.regs[REG_DX] = 0;
        }
        self.add_cycles_type(TimingType::Cwd);
    }
    #[inline]
    pub fn x9A(&mut self, databus: &mut DataBus) {
        /* 9A CALL Ap */
        let new_ip = self.fetch_code_u16(databus);
        let new_cs = self.fetch_code_u16(databus);
        if self.faulted {
            return;
        }
        self.far_call(databus, new_cs, new_ip);
        self.add_cycles_type(TimingType::CallFar);
    }
    #[inline]
    pub fn x9B(&mut self, databus: &mut DataBus) {
        /* 9B WAIT */
        if self.is_i286() && (self.msw & (MSW_MP | MSW_TS)) == (MSW_MP | MSW_TS) {
            self.raise_fault(databus, CpuFault::nm());
            return;
        }
        self.add_cycles_type(TimingType::Wait);
    }
    #[inline]
    pub fn x9C(&mut self, databus: &mut DataBus) {
        /* 9C PUSHF */
        let flags = self.build_flags_word();
        self.push(databus, flags);
        self.add_cycles_type(TimingType::Pushf);
    }
    #[inline]
    pub fn x9D(&mut self, databus: &mut DataBus) {
        /* 9D POPF */
        let flags = self.pop(databus);
        if !self.faulted {
            self.parse_flags_word(flags);
        }
        self.add_cycles_type(TimingType::Popf);
    }
    #[inline]
    pub fn x9E(&mut self) {
        /* 9E SAHF */
        let ah = self.reg8(REG_AH);
        self.cf = ah & 1;
        self.pf = (ah >> 2) & 1;
        self.af = (ah >> 4) & 1;
        self.zf = (ah >> 6) & 1;
        self.sf = (ah >> 7) & 1;
        self.add_cycles_type(TimingType::Sahf);
    }
    #[inline]
    pub fn x9F(&mut self) {
        /* 9F LAHF */
        self.set_reg8(REG_AH, (self.build_flags_word() & 0xFF) as u8);
        self.add_cycles_type(TimingType::Lahf);
    }
    #[inline]
    pub fn xA0(&mut self, databus: &mut DataBus) {
        /* A0 MOV AL Ob */
        let off = self.fetch_code_u16(databus);
        if self.faulted {
            return;
        }
        let val = self.mem_read8(databus, self.use_seg_id, off);
        if !self.faulted {
            self.set_reg8(REG_AL, val);
        }
        self.add_cycles_type(TimingType::MovAm8);
    }
    #[inline]
    pub fn xA1(&mut self, databus: &mut DataBus) {
        /* A1 MOV AX Ov */
        let off = self.fetch_code_u16(databus);
        if self.faulted {
            return;
        }
        let val = self.mem_read16(databus, self.use_seg_id, off);
        if !self.faulted {
            self.regs[REG_AX] = val;
        }
        self.add_cycles_type(TimingType::MovAm16);
    }
    #[inline]
    pub fn xA2(&mut self, databus: &mut DataBus) {
        /* A2 MOV Ob AL */
        let off = self.fetch_code_u16(databus);
        if self.faulted {
            return;
        }
        let al = self.reg8(REG_AL);
        self.mem_write8(databus, self.use_seg_id, off, al);
        self.add_cycles_type(TimingType::MovMa8);
    }
    #[inline]
    pub fn xA3(&mut self, databus: &mut DataBus) {
        /* A3 MOV Ov AX */
        let off = self.fetch_code_u16(databus);
        if self.faulted {
            return;
        }
        let ax = self.regs[REG_AX];
        self.mem_write16(databus, self.use_seg_id, off, ax);
        self.add_cycles_type(TimingType::MovMa16);
    }
    pub fn xA4(&mut self, databus: &mut DataBus) {
        /* A4 MOVSB */
        if self.rep_type != REP_NONE && self.regs[REG_CX] == 0 {
            self.add_rep_zero_cycles(TimingType::RepMovs8Base);
            return;
        }
        let z = self.mem_read8(databus, self.use_seg_id, self.regs[REG_SI]);
        self.mem_write8(databus, REG_ES, self.regs[REG_DI], z);
        if self.faulted {
            return;
        }
        if self.df != 0 {
            self.regs[REG_SI] = self.regs[REG_SI].wrapping_sub(1);
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_sub(1);
        } else {
            self.regs[REG_SI] = self.regs[REG_SI].wrapping_add(1);
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_add(1);
        }
        self.add_string_cycles(TimingType::Movs8, TimingType::RepMovs8Count);
        self.finish_rep_step(false);
    }
    pub fn xA5(&mut self, databus: &mut DataBus) {
        /* A5 MOVSW */
        if self.rep_type != REP_NONE && self.regs[REG_CX] == 0 {
            self.add_rep_zero_cycles(TimingType::RepMovs16Base);
            return;
        }
        let z = self.mem_read16(databus, self.use_seg_id, self.regs[REG_SI]);
        self.mem_write16(databus, REG_ES, self.regs[REG_DI], z);
        if self.faulted {
            return;
        }
        if self.df != 0 {
            self.regs[REG_SI] = self.regs[REG_SI].wrapping_sub(2);
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_sub(2);
        } else {
            self.regs[REG_SI] = self.regs[REG_SI].wrapping_add(2);
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_add(2);
        }
        self.add_string_cycles(TimingType::Movs16, TimingType::RepMovs16Count);
        self.finish_rep_step(false);
    }
    pub fn xA6(&mut self, databus: &mut DataBus) {
        /* A6 CMPSB */
        if self.rep_type != REP_NONE && self.regs[REG_CX] == 0 {
            self.add_rep_zero_cycles(TimingType::RepCmps8Base);
            return;
        }
        let oper1 = self.mem_read8(databus, self.use_seg_id, self.regs[REG_SI]);
        let oper2 = self.mem_read8(databus, REG_ES, self.regs[REG_DI]);
        if self.faulted {
            return;
        }
        if self.df != 0 {
            self.regs[REG_SI] = self.regs[REG_SI].wrapping_sub(1);
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_sub(1);
        } else {
            self.regs[REG_SI] = self.regs[REG_SI].wrapping_add(1);
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_add(1);
        }
        self.flag_sub8(oper1, oper2);
        self.add_string_cycles(TimingType::Cmps8, TimingType::RepCmps8Count);
        self.finish_rep_step(true);
    }
    pub fn xA7(&mut self, databus: &mut DataBus) {
        /* A7 CMPSW */
        if self.rep_type != REP_NONE && self.regs[REG_CX] == 0 {
            self.add_rep_zero_cycles(TimingType::RepCmps16Base);
            return;
        }
        let oper1 = self.mem_read16(databus, self.use_seg_id, self.regs[REG_SI]);
        let oper2 = self.mem_read16(databus, REG_ES, self.regs[REG_DI]);
        if self.faulted {
            return;
        }
        if self.df != 0 {
            self.regs[REG_SI] = self.regs[REG_SI].wrapping_sub(2);
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_sub(2);
        } else {
            self.regs[REG_SI] = self.regs[REG_SI].wrapping_add(2);
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_add(2);
        }
        self.flag_sub16(oper1, oper2);
        self.add_string_cycles(TimingType::Cmps16, TimingType::RepCmps16Count);
        self.finish_rep_step(true);
    }
    #[inline]
    pub fn xA8(&mut self, databus: &mut DataBus) {
        /* A8 TEST AL Ib */
        let oper2 = self.fetch_code_u8(databus);
        if self.faulted {
            return;
        }
        let oper1 = self.reg8(REG_AL);
        self.flag_log8(oper1 & oper2);
        self.add_cycles_type(TimingType::AluRi8);
    }
    #[inline]
    pub fn xA9(&mut self, databus: &mut DataBus) {
        /* A9 TEST AX Iv */
        let oper2 = self.fetch_code_u16(databus);
        if self.faulted {
            return;
        }
        let oper1 = self.regs[REG_AX];
        self.flag_log16(oper1 & oper2);
        self.add_cycles_type(TimingType::AluRi16);
    }
    pub fn xAA(&mut self, databus: &mut DataBus) {
        /* AA STOSB */
        if self.rep_type != REP_NONE && self.regs[REG_CX] == 0 {
            self.add_rep_zero_cycles(TimingType::RepStos8Base);
            return;
        }
        let al = self.reg8(REG_AL);
        self.mem_write8(databus, REG_ES, self.regs[REG_DI], al);
        if self.faulted {
            return;
        }
        if self.df != 0 {
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_sub(1);
        } else {
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_add(1);
        }
        self.add_string_cycles(TimingType::Stos8, TimingType::RepStos8Count);
        self.finish_rep_step(false);
    }
    pub fn xAB(&mut self, databus: &mut DataBus) {
        /* AB STOSW */
        if self.rep_type != REP_NONE && self.regs[REG_CX] == 0 {
            self.add_rep_zero_cycles(TimingType::RepStos16Base);
            return;
        }
        let ax = self.regs[REG_AX];
        self.mem_write16(databus, REG_ES, self.regs[REG_DI], ax);
        if self.faulted {
            return;
        }
        if self.df != 0 {
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_sub(2);
        } else {
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_add(2);
        }
        self.add_string_cycles(TimingType::Stos16, TimingType::RepStos16Count);
        self.finish_rep_step(false);
    }
    pub fn xAC(&mut self, databus: &mut DataBus) {
        /* AC LODSB */
        if self.rep_type != REP_NONE && self.regs[REG_CX] == 0 {
            self.add_rep_zero_cycles(TimingType::RepLods8Base);
            return;
        }
        let v = self.mem_read8(databus, self.use_seg_id, self.regs[REG_SI]);
        if self.faulted {
            return;
        }
        self.set_reg8(REG_AL, v);
        if self.df != 0 {
            self.regs[REG_SI] = self.regs[REG_SI].wrapping_sub(1);
        } else {
            self.regs[REG_SI] = self.regs[REG_SI].wrapping_add(1);
        }
        self.add_string_cycles(TimingType::Lods8, TimingType::RepLods8Count);
        self.finish_rep_step(false);
    }
    pub fn xAD(&mut self, databus: &mut DataBus) {
        /* AD LODSW */
        if self.rep_type != REP_NONE && self.regs[REG_CX] == 0 {
            self.add_rep_zero_cycles(TimingType::RepLods16Base);
            return;
        }
        let val = self.mem_read16(databus, self.use_seg_id, self.regs[REG_SI]);
        if self.faulted {
            return;
        }
        self.regs[REG_AX] = val;
        if self.df != 0 {
            self.regs[REG_SI] = self.regs[REG_SI].wrapping_sub(2);
        } else {
            self.regs[REG_SI] = self.regs[REG_SI].wrapping_add(2);
        }
        self.add_string_cycles(TimingType::Lods16, TimingType::RepLods16Count);
        self.finish_rep_step(false);
    }
    pub fn xAE(&mut self, databus: &mut DataBus) {
        /* AE SCASB */
        if self.rep_type != REP_NONE && self.regs[REG_CX] == 0 {
            self.add_rep_zero_cycles(TimingType::RepScas8Base);
            return;
        }
        let oper2 = self.mem_read8(databus, REG_ES, self.regs[REG_DI]);
        if self.faulted {
            return;
        }
        let oper1 = self.reg8(REG_AL);
        self.flag_sub8(oper1, oper2);
        if self.df != 0 {
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_sub(1);
        } else {
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_add(1);
        }
        self.add_string_cycles(TimingType::Scas8, TimingType::RepScas8Count);
        self.finish_rep_step(true);
    }
    pub fn xAF(&mut self, databus: &mut DataBus) {
        /* AF SCASW */
        if self.rep_type != REP_NONE && self.regs[REG_CX] == 0 {
            self.add_rep_zero_cycles(TimingType::RepScas16Base);
            return;
        }
        let oper2 = self.mem_read16(databus, REG_ES, self.regs[REG_DI]);
        if self.faulted {
            return;
        }
        let oper1 = self.regs[REG_AX];
        self.flag_sub16(oper1, oper2);
        if self.df != 0 {
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_sub(2);
        } else {
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_add(2);
        }
        self.add_string_cycles(TimingType::Scas16, TimingType::RepScas16Count);
        self.finish_rep_step(true);
    }
    #[inline]
    pub fn xC0(&mut self, databus: &mut DataBus) {
        /* C0 GRP2 byte imm8 (V30: unmasked, 80286: masked by 0x1F) */
        self.mod_reg_rm(databus);
        let val = self.read_rm_8(databus, self.rm);
        let imm_raw = self.fetch_code_u8(databus);
        if self.faulted {
            return;
        }
        let imm = if self.is_i286() {
            imm_raw & 0x1F
        } else {
            imm_raw
        };
        let v = self.op_group2_8(val, imm);
        self.write_rm_8(databus, self.rm, v);
        self.add_cycles_type_m(TimingType::RotRegBase, TimingType::RotM8Base);
        self.add_cycles(self.cycle_cost(TimingType::RotRegBit) * (imm as u64));
    }
    #[inline]
    pub fn xC1(&mut self, databus: &mut DataBus) {
        /* C1 GRP2 word imm8 (V30: unmasked, 80286: masked by 0x1F) */
        self.mod_reg_rm(databus);
        let val = self.read_rm_16(databus, self.rm);
        let imm_raw = self.fetch_code_u8(databus);
        if self.faulted {
            return;
        }
        let imm = if self.is_i286() {
            imm_raw & 0x1F
        } else {
            imm_raw
        };
        let v = self.op_group2_16(val, imm);
        self.write_rm_16(databus, self.rm, v);
        self.add_cycles_type_m(TimingType::RotRegBase, TimingType::RotM16Base);
        self.add_cycles(self.cycle_cost(TimingType::RotRegBit) * (imm as u64));
    }
    #[inline]
    pub fn xC2(&mut self, databus: &mut DataBus) {
        /* C2 RET Iw */
        let pop_bytes = self.fetch_code_u16(databus);
        let new_ip = self.pop(databus);
        if self.faulted {
            return;
        }
        self.ip = new_ip;
        self.regs[REG_SP] = self.regs[REG_SP].wrapping_add(pop_bytes);
        self.flush_prefetch();
        self.add_cycles_type(TimingType::RetNearImm);
    }
    #[inline]
    pub fn xC3(&mut self, databus: &mut DataBus) {
        /* C3 RET */
        let v = self.pop(databus);
        if self.faulted {
            return;
        }
        self.ip = v;
        self.flush_prefetch();
        self.add_cycles_type(TimingType::RetNear);
    }
    pub fn xC4(&mut self, databus: &mut DataBus) {
        /* C4 LES Gv Mp */
        self.mod_reg_rm(databus);
        if self.faulted {
            return;
        }
        if self.is_i286() && self.mode == 3 {
            self.raise_fault(databus, CpuFault::ud());
            return;
        }
        let off = self.calc_ea_offset(self.rm);
        if self.is_i286() && off > 0xFFFC {
            let _ = self.mem_read16(databus, self.use_seg_id, 0xFFFF);
            return;
        }
        let ptr_off = self.mem_read16(databus, self.use_seg_id, off);
        let ptr_seg = self.mem_read16(databus, self.use_seg_id, off.wrapping_add(2));
        if self.faulted {
            return;
        }
        if self.load_data_or_stack_seg(databus, REG_ES, ptr_seg) {
            self.set_modrm_reg_16(self.reg, ptr_off);
        }
        self.add_cycles_type(TimingType::LoadPtr);
    }
    pub fn xC5(&mut self, databus: &mut DataBus) {
        /* C5 LDS Gv Mp */
        self.mod_reg_rm(databus);
        if self.faulted {
            return;
        }
        if self.is_i286() && self.mode == 3 {
            self.raise_fault(databus, CpuFault::ud());
            return;
        }
        let off = self.calc_ea_offset(self.rm);
        if self.is_i286() && off > 0xFFFC {
            let _ = self.mem_read16(databus, self.use_seg_id, 0xFFFF);
            return;
        }
        let ptr_off = self.mem_read16(databus, self.use_seg_id, off);
        let ptr_seg = self.mem_read16(databus, self.use_seg_id, off.wrapping_add(2));
        if self.faulted {
            return;
        }
        if self.load_data_or_stack_seg(databus, REG_DS, ptr_seg) {
            self.set_modrm_reg_16(self.reg, ptr_off);
        }
        self.add_cycles_type(TimingType::LoadPtr);
    }
    #[inline]
    pub fn xC6(&mut self, databus: &mut DataBus) {
        /* C6 MOV Eb Ib */
        self.mod_reg_rm(databus);
        if self.faulted {
            return;
        }
        if self.is_i286() && self.reg != 0 {
            self.raise_fault(databus, CpuFault::ud());
            return;
        }
        let v = self.fetch_code_u8(databus);
        if self.faulted {
            return;
        }
        self.write_rm_8(databus, self.rm, v);
        self.add_cycles_type_m(TimingType::MovRi8, TimingType::MovMi8);
    }
    #[inline]
    pub fn xC7(&mut self, databus: &mut DataBus) {
        /* C7 MOV Ev Iv */
        self.mod_reg_rm(databus);
        if self.faulted {
            return;
        }
        if self.is_i286() && self.reg != 0 {
            self.raise_fault(databus, CpuFault::ud());
            return;
        }
        let v = self.fetch_code_u16(databus);
        if self.faulted {
            return;
        }
        self.write_rm_16(databus, self.rm, v);
        self.add_cycles_type_m(TimingType::MovRi16, TimingType::MovMi16);
    }
    pub fn xC8(&mut self, databus: &mut DataBus) {
        /* C8 ENTER / PREPARE (V30 / 80186+) */
        let stack_size = self.fetch_code_u16(databus);
        let nest_raw = self.fetch_code_u8(databus);
        if self.faulted {
            return;
        }
        let nest_level = nest_raw & 0x1F;
        let level = nest_level as u64;
        if level == 0 {
            self.add_cycles_type(TimingType::Enter0);
        } else if level == 1 {
            self.add_cycles_type(TimingType::Enter1);
        } else {
            self.add_cycles_type(TimingType::EnterBase);
            self.add_cycles(self.cycle_cost(TimingType::EnterCount) * (level - 1));
        }
        let old_bp = self.regs[REG_BP];
        self.push(databus, old_bp);
        if self.faulted {
            return;
        }
        let frame_temp = self.regs[REG_SP];
        if nest_level > 0 {
            let mut bp_walk = old_bp;
            for _ in 1..nest_level {
                bp_walk = bp_walk.wrapping_sub(2);
                let display_ptr = self.mem_read16(databus, REG_SS, bp_walk);
                self.push(databus, display_ptr);
                if self.faulted {
                    return;
                }
            }
            self.push(databus, frame_temp);
            if self.faulted {
                return;
            }
        }
        self.regs[REG_BP] = frame_temp;
        self.regs[REG_SP] = self.regs[REG_SP].wrapping_sub(stack_size);
    }
    #[inline]
    pub fn xC9(&mut self, databus: &mut DataBus) {
        /* C9 LEAVE (80186+) */
        let old_bp = self.regs[REG_BP];
        self.regs[REG_SP] = old_bp;
        let new_bp = self.pop(databus);
        if !self.faulted {
            self.regs[REG_BP] = new_bp;
        }
        self.add_cycles_type(TimingType::Leave);
    }
    #[inline]
    pub fn xCA(&mut self, databus: &mut DataBus) {
        /* CA RETF Iw */
        let pop_bytes = self.fetch_code_u16(databus);
        if self.faulted {
            return;
        }
        self.far_ret(databus, pop_bytes);
        self.add_cycles_type(TimingType::RetFarImm);
    }
    #[inline]
    pub fn xCB(&mut self, databus: &mut DataBus) {
        /* CB RETF */
        self.far_ret(databus, 0);
        self.add_cycles_type(TimingType::RetFar);
    }
    #[inline]
    pub fn xCC(&mut self, databus: &mut DataBus) {
        /* CC INT 3 */
        self.deliver_software_int(databus, 3);
        self.add_cycles_type(TimingType::Int3);
    }
    #[inline]
    pub fn xCD(&mut self, databus: &mut DataBus) {
        /* CD INT Ib */
        let int_num = self.fetch_code_u8(databus);
        if self.faulted {
            return;
        }
        self.deliver_software_int(databus, int_num);
        self.add_cycles_type(TimingType::IntImm);
    }
    #[inline]
    pub fn xCE(&mut self, databus: &mut DataBus) {
        /* CE INTO */
        if self.of != 0 {
            self.deliver_software_int(databus, 4);
            self.add_cycles_type(TimingType::IntoT);
        } else {
            self.add_cycles_type(TimingType::IntoNt);
        }
    }
    #[inline]
    pub fn xCF(&mut self, databus: &mut DataBus) {
        /* CF IRET */
        self.iret_op(databus);
        self.add_cycles_type(TimingType::Iret);
    }
    #[inline]
    pub fn xD0(&mut self, databus: &mut DataBus) {
        /* D0 GRP2 Eb 1 */
        self.mod_reg_rm(databus);
        let val = self.read_rm_8(databus, self.rm);
        if self.faulted {
            return;
        }
        let v = self.op_group2_8(val, 1);
        self.write_rm_8(databus, self.rm, v);
        self.add_cycles_type_m(TimingType::RotReg1, TimingType::RotM8_1);
    }
    #[inline]
    pub fn xD1(&mut self, databus: &mut DataBus) {
        /* D1 GRP2 Ev 1 */
        self.mod_reg_rm(databus);
        let val = self.read_rm_16(databus, self.rm);
        if self.faulted {
            return;
        }
        let v = self.op_group2_16(val, 1);
        self.write_rm_16(databus, self.rm, v);
        self.add_cycles_type_m(TimingType::RotReg1, TimingType::RotM16_1);
    }
    #[inline]
    pub fn xD2(&mut self, databus: &mut DataBus) {
        /* D2 GRP2 Eb CL (V30: unmasked, 80286: masked by 0x1F) */
        self.mod_reg_rm(databus);
        let val = self.read_rm_8(databus, self.rm);
        if self.faulted {
            return;
        }
        let cl_raw = self.reg8(REG_CL);
        let cl = if self.is_i286() {
            cl_raw & 0x1F
        } else {
            cl_raw
        };
        let v = self.op_group2_8(val, cl);
        self.write_rm_8(databus, self.rm, v);
        self.add_cycles_type_m(TimingType::RotRegBase, TimingType::RotM8Base);
        self.add_cycles(self.cycle_cost(TimingType::RotRegBit) * (cl as u64));
    }
    #[inline]
    pub fn xD3(&mut self, databus: &mut DataBus) {
        /* D3 GRP2 Ev CL (V30: unmasked, 80286: masked by 0x1F) */
        self.mod_reg_rm(databus);
        let val = self.read_rm_16(databus, self.rm);
        if self.faulted {
            return;
        }
        let cl_raw = self.reg8(REG_CL);
        let cl = if self.is_i286() {
            cl_raw & 0x1F
        } else {
            cl_raw
        };
        let v = self.op_group2_16(val, cl);
        self.write_rm_16(databus, self.rm, v);
        self.add_cycles_type_m(TimingType::RotRegBase, TimingType::RotM16Base);
        self.add_cycles(self.cycle_cost(TimingType::RotRegBit) * (cl as u64));
    }
    pub fn xD4(&mut self, databus: &mut DataBus) {
        /* D4 AAM (V30: always base 10; 80286: uses imm8, base 0 -> #DE) */
        let imm = self.fetch_code_u8(databus);
        if self.faulted {
            return;
        }
        let al = self.reg8(REG_AL);
        if self.is_i286() {
            if imm == 0 {
                self.raise_fault(databus, CpuFault::de());
                return;
            }
            let ah = al / imm;
            let rem = al % imm;
            self.set_reg8(REG_AH, ah);
            self.set_reg8(REG_AL, rem);
            self.flag_szp8(rem);
        } else {
            let rem = al % 10;
            self.set_reg8(REG_AH, al / 10);
            self.set_reg8(REG_AL, rem);
            self.flag_szp8(rem);
        }
        self.add_cycles_type(TimingType::Aam);
    }
    pub fn xD5(&mut self, databus: &mut DataBus) {
        /* D5 AAD (V30: always base 10; 80286: uses imm8) */
        let imm = self.fetch_code_u8(databus);
        if self.faulted {
            return;
        }
        let base = if self.is_i286() { imm } else { 10 };
        let v1 = self.reg8(REG_AH);
        let v2 = self.reg8(REG_AL);
        let res = v1.wrapping_mul(base).wrapping_add(v2);
        self.set_reg8(REG_AL, res);
        self.set_reg8(REG_AH, 0);
        self.flag_szp8(res);
        self.add_cycles_type(TimingType::Aad);
    }
    #[inline]
    pub fn xD6(&mut self, databus: &mut DataBus) {
        if self.is_i286() {
            /* D6 SALC (Intel undocumented Set AL from Carry) */
            self.set_reg8(REG_AL, if self.cf != 0 { 0xFF } else { 0x00 });
            self.add_cycles(2);
        } else {
            /* D6 XLAT alias on NEC V20/V30 */
            self.xD7(databus);
        }
    }
    #[inline]
    pub fn xD7(&mut self, databus: &mut DataBus) {
        /* D7 XLAT */
        let off = self.regs[REG_BX].wrapping_add(self.reg8(REG_AL) as u16);
        let v = self.mem_read8(databus, self.use_seg_id, off);
        if !self.faulted {
            self.set_reg8(REG_AL, v);
        }
        self.add_cycles_type(TimingType::Xlat);
    }
    #[inline]
    pub fn xD8_DF(&mut self, databus: &mut DataBus) {
        /* escape to x87 FPU (80287 not present: check MSW.EM/TS on 80286 -> #NM) */
        if self.is_i286() && (self.msw & (MSW_EM | MSW_TS)) != 0 {
            self.raise_fault(databus, CpuFault::nm());
            return;
        }
        self.mod_reg_rm(databus);
        self.add_cycles_type(TimingType::Nop);
    }
    #[inline]
    pub fn xE0(&mut self, databus: &mut DataBus) {
        /* E0 LOOPNZ Jb */
        let rel = Self::sign_ext(self.fetch_code_u8(databus)) as u16;
        if self.faulted {
            return;
        }
        self.regs[REG_CX] = self.regs[REG_CX].wrapping_sub(1);
        if (self.regs[REG_CX] != 0) && (self.zf == 0) {
            self.ip = self.ip.wrapping_add(rel);
            self.flush_prefetch();
            self.add_cycles_type(TimingType::LoopeT);
        } else {
            self.add_cycles_type(TimingType::LoopeNt);
        }
    }
    #[inline]
    pub fn xE1(&mut self, databus: &mut DataBus) {
        /* E1 LOOPZ Jb */
        let rel = Self::sign_ext(self.fetch_code_u8(databus)) as u16;
        if self.faulted {
            return;
        }
        self.regs[REG_CX] = self.regs[REG_CX].wrapping_sub(1);
        if (self.regs[REG_CX] != 0) && (self.zf != 0) {
            self.ip = self.ip.wrapping_add(rel);
            self.flush_prefetch();
            self.add_cycles_type(TimingType::LoopeT);
        } else {
            self.add_cycles_type(TimingType::LoopeNt);
        }
    }
    #[inline]
    pub fn xE2(&mut self, databus: &mut DataBus) {
        /* E2 LOOP Jb */
        let rel = Self::sign_ext(self.fetch_code_u8(databus)) as u16;
        if self.faulted {
            return;
        }
        self.regs[REG_CX] = self.regs[REG_CX].wrapping_sub(1);
        if self.regs[REG_CX] != 0 {
            self.ip = self.ip.wrapping_add(rel);
            self.flush_prefetch();
            self.add_cycles_type(TimingType::LoopT);
        } else {
            self.add_cycles_type(TimingType::LoopNt);
        }
    }
    #[inline]
    pub fn xE3(&mut self, databus: &mut DataBus) {
        /* E3 JCXZ Jb */
        let rel = Self::sign_ext(self.fetch_code_u8(databus)) as u16;
        if self.faulted {
            return;
        }
        if self.regs[REG_CX] == 0 {
            self.ip = self.ip.wrapping_add(rel);
            self.flush_prefetch();
            self.add_cycles_type(TimingType::JcxzT);
        } else {
            self.add_cycles_type(TimingType::JcxzNt);
        }
    }
    #[inline]
    pub fn xE4(&mut self, databus: &mut DataBus) {
        /* E4 IN AL Ib */
        let port = self.fetch_code_u8(databus) as u16;
        if self.faulted || !self.check_iopl(databus) {
            return;
        }
        self.set_reg8(REG_AL, databus.read_port_u8(port));
        self.add_cycles_type(TimingType::InImm8);
    }
    #[inline]
    pub fn xE5(&mut self, databus: &mut DataBus) {
        /* E5 IN AX Ib */
        let port = self.fetch_code_u8(databus) as u16;
        if self.faulted || !self.check_iopl(databus) {
            return;
        }
        self.regs[REG_AX] = databus.read_port_u16(port);
        self.add_cycles_type(TimingType::InImm16);
    }
    #[inline]
    pub fn xE6(&mut self, databus: &mut DataBus) {
        /* E6 OUT Ib AL */
        let port = self.fetch_code_u8(databus) as u16;
        if self.faulted || !self.check_iopl(databus) {
            return;
        }
        self.refill_prefetch(databus);
        databus.write_port_u8(port, self.reg8(REG_AL));
        self.add_cycles_type(TimingType::OutImm8);
    }
    #[inline]
    pub fn xE7(&mut self, databus: &mut DataBus) {
        /* E7 OUT Ib AX */
        let port = self.fetch_code_u8(databus) as u16;
        if self.faulted || !self.check_iopl(databus) {
            return;
        }
        self.refill_prefetch(databus);
        databus.write_port_u16(port, self.regs[REG_AX]);
        self.add_cycles_type(TimingType::OutImm16);
    }
    #[inline]
    pub fn xE8(&mut self, databus: &mut DataBus) {
        /* E8 CALL Jv */
        let rel = self.fetch_code_u16(databus);
        if self.faulted {
            return;
        }
        let ret_ip = self.ip;
        self.push(databus, ret_ip);
        if !self.faulted {
            self.ip = ret_ip.wrapping_add(rel);
            self.flush_prefetch();
        }
        self.add_cycles_type(TimingType::CallNear);
    }
    #[inline]
    pub fn xE9(&mut self, databus: &mut DataBus) {
        /* E9 JMP Jv */
        let rel = self.fetch_code_u16(databus);
        if self.faulted {
            return;
        }
        self.ip = self.ip.wrapping_add(rel);
        self.flush_prefetch();
        self.add_cycles_type(TimingType::JmpNear);
    }
    #[inline]
    pub fn xEA(&mut self, databus: &mut DataBus) {
        /* EA JMP Ap */
        let new_ip = self.fetch_code_u16(databus);
        let new_cs = self.fetch_code_u16(databus);
        if self.faulted {
            return;
        }
        self.far_jmp(databus, new_cs, new_ip);
        self.add_cycles_type(TimingType::JmpFar);
    }
    #[inline]
    pub fn xEB(&mut self, databus: &mut DataBus) {
        /* EB JMP Jb */
        let rel = Self::sign_ext(self.fetch_code_u8(databus)) as u16;
        if self.faulted {
            return;
        }
        self.ip = self.ip.wrapping_add(rel);
        self.flush_prefetch();
        self.add_cycles_type(TimingType::JmpShort);
    }
    #[inline]
    pub fn xEC(&mut self, databus: &mut DataBus) {
        /* EC IN AL DX */
        if !self.check_iopl(databus) {
            return;
        }
        let port = self.regs[REG_DX];
        self.set_reg8(REG_AL, databus.read_port_u8(port));
        self.add_cycles_type(TimingType::InDx8);
    }
    #[inline]
    pub fn xED(&mut self, databus: &mut DataBus) {
        /* ED IN AX DX */
        if !self.check_iopl(databus) {
            return;
        }
        let port = self.regs[REG_DX];
        self.regs[REG_AX] = databus.read_port_u16(port);
        self.add_cycles_type(TimingType::InDx16);
    }
    #[inline]
    pub fn xEE(&mut self, databus: &mut DataBus) {
        /* EE OUT DX AL */
        if !self.check_iopl(databus) {
            return;
        }
        let port = self.regs[REG_DX];
        self.refill_prefetch(databus);
        databus.write_port_u8(port, self.reg8(REG_AL));
        self.add_cycles_type(TimingType::OutDx8);
    }
    #[inline]
    pub fn xEF(&mut self, databus: &mut DataBus) {
        /* EF OUT DX AX */
        if !self.check_iopl(databus) {
            return;
        }
        let port = self.regs[REG_DX];
        self.refill_prefetch(databus);
        databus.write_port_u16(port, self.regs[REG_AX]);
        self.add_cycles_type(TimingType::OutDx16);
    }
    #[inline]
    pub fn xF0(&mut self, databus: &mut DataBus) {
        /* F0 LOCK / BUSLOCK prefix (80286 PM: requires CPL <= IOPL) */
        if !self.check_iopl(databus) {
            return;
        }
        self.skip_intr = true;
        self.add_cycles_type(TimingType::Override);
    }
    #[inline]
    pub fn xF4(&mut self, databus: &mut DataBus) {
        /* F4 HLT (80286 PM: requires CPL == 0) */
        if !self.check_cpl0(databus) {
            return;
        }
        self.hlt_state = true;
        self.add_cycles_type(TimingType::Hlt);
    }
    #[inline]
    pub fn xF5(&mut self) {
        /* F5 CMC */
        self.cf = if self.cf == 0 { 1 } else { 0 };
        self.add_cycles_type(TimingType::FlagOps);
    }
    #[inline]
    pub fn xF6(&mut self, databus: &mut DataBus) {
        /* F6 GRP3a Eb */
        self.mod_reg_rm(databus);
        let oper1 = self.read_rm_8(databus, self.rm);
        if self.faulted {
            return;
        }
        match self.reg {
            0 | 1 => {
                /* TEST */
                let imm = self.fetch_code_u8(databus);
                if self.faulted {
                    return;
                }
                self.flag_log8(oper1 & imm);
                self.add_cycles_type_m(TimingType::AluRi8, TimingType::AluMi8Ro);
            }
            2 => {
                /* NOT */
                self.write_rm_8(databus, self.rm, !oper1);
                self.add_cycles_type_m(TimingType::NegnotR8, TimingType::NegnotM8);
            }
            3 => {
                /* NEG */
                let res = (!oper1).wrapping_add(1);
                self.flag_sub8(0, oper1);
                self.cf = if res == 0 { 0 } else { 1 };
                self.write_rm_8(databus, self.rm, res);
                self.add_cycles_type_m(TimingType::NegnotR8, TimingType::NegnotM8);
            }
            4 => {
                /* MUL r/m8 */
                let prod = oper1 as u32 * self.reg8(REG_AL) as u32;
                self.regs[REG_AX] = (prod & 0xFFFF) as u16;
                if self.reg8(REG_AH) != 0 {
                    self.cf = 1;
                    self.of = 1;
                } else {
                    self.cf = 0;
                    self.of = 0;
                }
                self.add_cycles_type_m(TimingType::MulR8, TimingType::MulM8);
            }
            5 => {
                /* IMUL r/m8 */
                let op1 = self.reg8(REG_AL) as i8 as i16;
                let op2 = oper1 as i8 as i16;
                let prod = op1 * op2;
                let res8 = prod as i8;
                self.regs[REG_AX] = prod as u16;
                let overflow = prod != res8 as i16;
                self.cf = overflow as u8;
                self.of = overflow as u8;
                self.add_cycles_type_m(TimingType::ImulR8, TimingType::ImulM8);
            }
            6 => {
                /* DIV */
                self.op_div_8(databus, self.regs[REG_AX], oper1);
                self.add_cycles_type_m(TimingType::DivR8, TimingType::DivM8);
            }
            7 => {
                /* IDIV */
                self.op_idiv_8(databus, self.regs[REG_AX], oper1);
                self.add_cycles_type_m(TimingType::IdivR8, TimingType::IdivM8);
            }
            _ => {}
        }
    }
    #[inline]
    pub fn xF7(&mut self, databus: &mut DataBus) {
        /* F7 GRP3b Ev */
        self.mod_reg_rm(databus);
        let oper1 = self.read_rm_16(databus, self.rm);
        if self.faulted {
            return;
        }
        match self.reg {
            0 | 1 => {
                /* TEST */
                let imm = self.fetch_code_u16(databus);
                if self.faulted {
                    return;
                }
                self.flag_log16(oper1 & imm);
                self.add_cycles_type_m(TimingType::AluRi16, TimingType::AluMi16Ro);
            }
            2 => {
                /* NOT */
                self.write_rm_16(databus, self.rm, !oper1);
                self.add_cycles_type_m(TimingType::NegnotR16, TimingType::NegnotM16);
            }
            3 => {
                /* NEG */
                let res = (!oper1).wrapping_add(1);
                self.flag_sub16(0, oper1);
                self.cf = if res != 0 { 1 } else { 0 };
                self.write_rm_16(databus, self.rm, res);
                self.add_cycles_type_m(TimingType::NegnotR16, TimingType::NegnotM16);
            }
            4 => {
                /* MUL r/m16 */
                let prod = oper1 as u32 * self.regs[REG_AX] as u32;
                self.regs[REG_AX] = (prod & 0xffff) as u16;
                self.regs[REG_DX] = (prod >> 16) as u16;
                if self.regs[REG_DX] != 0 {
                    self.cf = 1;
                    self.of = 1;
                } else {
                    self.cf = 0;
                    self.of = 0;
                }
                self.add_cycles_type_m(TimingType::MulR16, TimingType::MulM16);
            }
            5 => {
                /* IMUL */
                let mut t1 = self.regs[REG_AX] as u32;
                let mut t2 = oper1 as u32;
                if (t1 & 0x8000) != 0 {
                    t1 |= 0xffff0000;
                }
                if (t2 & 0x8000) != 0 {
                    t2 |= 0xffff0000;
                }
                let prod = t1.wrapping_mul(t2);
                self.regs[REG_AX] = (prod & 0xffff) as u16;
                self.regs[REG_DX] = (prod >> 16) as u16;
                let ax = self.regs[REG_AX];
                let dx = self.regs[REG_DX];
                if (dx == 0 && (ax & 0x8000) == 0) || (dx == 0xFFFF && (ax & 0x8000) != 0) {
                    self.cf = 0;
                    self.of = 0;
                } else {
                    self.cf = 1;
                    self.of = 1;
                }
                self.add_cycles_type_m(TimingType::ImulR16, TimingType::ImulM16);
            }
            6 => {
                /* DIV */
                self.op_div_16(
                    databus,
                    (self.regs[REG_DX] as u32) << 16 | self.regs[REG_AX] as u32,
                    oper1,
                );
                self.add_cycles_type_m(TimingType::DivR16, TimingType::DivM16);
            }
            7 => {
                /* IDIV */
                self.op_idiv_16(
                    databus,
                    (self.regs[REG_DX] as u32) << 16 | self.regs[REG_AX] as u32,
                    oper1,
                );
                self.add_cycles_type_m(TimingType::IdivR16, TimingType::IdivM16);
            }
            _ => {}
        }
    }
    #[inline]
    pub fn xF8(&mut self) {
        /* CLC */
        self.cf = 0;
        self.add_cycles_type(TimingType::FlagOps);
    }
    #[inline]
    pub fn xF9(&mut self) {
        /* STC */
        self.cf = 1;
        self.add_cycles_type(TimingType::FlagOps);
    }
    #[inline]
    pub fn xFA(&mut self, databus: &mut DataBus) {
        /* CLI (80286 PM: requires CPL <= IOPL) */
        if !self.check_iopl(databus) {
            return;
        }
        self.ifl = 0;
        self.add_cycles_type(TimingType::FlagOps);
    }
    #[inline]
    pub fn xFB(&mut self, databus: &mut DataBus) {
        /* STI (80286 PM: requires CPL <= IOPL) */
        if !self.check_iopl(databus) {
            return;
        }
        self.ifl = 1;
        self.skip_intr = true;
        self.add_cycles_type(TimingType::FlagOps);
    }
    #[inline]
    pub fn xFC(&mut self) {
        /* CLD */
        self.df = 0;
        self.add_cycles_type(TimingType::FlagOps);
    }
    #[inline]
    pub fn xFD(&mut self) {
        /* STD */
        self.df = 1;
        self.add_cycles_type(TimingType::FlagOps);
    }
    pub fn xFE(&mut self, databus: &mut DataBus) {
        /* FE GRP4 Eb */
        self.mod_reg_rm(databus);
        if self.faulted {
            return;
        }
        if self.reg >= 2 {
            if self.is_i286() {
                self.raise_fault(databus, CpuFault::ud());
                return;
            }
            #[cfg(debug_assertions)]
            log::warn!(
                "V30 undefined 0xFE /{} at {:04X}:{:04X}",
                self.reg,
                self.seg_regs[REG_CS],
                self.first_ip
            );
            self.add_cycles_type(TimingType::Nop);
            return;
        }
        let oper1 = self.read_rm_8(databus, self.rm);
        if self.faulted {
            return;
        }
        let old_cf = self.cf;
        let res = if self.reg == 0 {
            self.alu_add8(oper1, 1)
        } else {
            self.alu_sub8(oper1, 1)
        };
        self.cf = old_cf;
        self.write_rm_8(databus, self.rm, res);
        self.add_cycles_type_m(TimingType::IncdecR8, TimingType::IncdecM8);
    }
    #[inline]
    pub fn xFF(&mut self, databus: &mut DataBus) {
        /* FF GRP5 Ev */
        self.mod_reg_rm(databus);
        if self.faulted {
            return;
        }
        match self.reg {
            0 => {
                /* INC Ev */
                let oper1 = self.read_rm_16(databus, self.rm);
                if self.faulted {
                    return;
                }
                let old_cf = self.cf;
                let res = self.alu_add16(oper1, 1);
                self.cf = old_cf;
                self.write_rm_16(databus, self.rm, res);
                self.add_cycles_type_m(TimingType::IncdecR16, TimingType::IncdecM16);
            }
            1 => {
                /* DEC Ev */
                let oper1 = self.read_rm_16(databus, self.rm);
                if self.faulted {
                    return;
                }
                let old_cf = self.cf;
                let res = self.alu_sub16(oper1, 1);
                self.cf = old_cf;
                self.write_rm_16(databus, self.rm, res);
                self.add_cycles_type_m(TimingType::IncdecR16, TimingType::IncdecM16);
            }
            2 => {
                /* CALL Ev */
                let target = self.read_rm_16(databus, self.rm);
                if self.faulted {
                    return;
                }
                let ret_ip = self.ip;
                self.push(databus, ret_ip);
                if !self.faulted {
                    self.ip = target;
                    self.flush_prefetch();
                }
                self.add_cycles_type_m(TimingType::CallR16, TimingType::CallM16);
            }
            3 => {
                /* CALL Mp */
                if self.is_i286() && self.mode == 3 {
                    self.raise_fault(databus, CpuFault::ud());
                    return;
                }
                let off = self.calc_ea_offset(self.rm);
                if self.is_i286() && off > 0xFFFC {
                    let _ = self.mem_read16(databus, self.use_seg_id, 0xFFFF);
                    return;
                }
                let new_ip = self.mem_read16(databus, self.use_seg_id, off);
                let new_cs = self.mem_read16(databus, self.use_seg_id, off.wrapping_add(2));
                if self.faulted {
                    return;
                }
                self.far_call(databus, new_cs, new_ip);
                self.add_cycles_type(TimingType::CallM32);
            }
            4 => {
                /* JMP Ev */
                let target = self.read_rm_16(databus, self.rm);
                if self.faulted {
                    return;
                }
                self.ip = target;
                self.flush_prefetch();
                self.add_cycles_type_m(TimingType::JmpR16, TimingType::JmpM16);
            }
            5 => {
                /* JMP Mp */
                if self.is_i286() && self.mode == 3 {
                    self.raise_fault(databus, CpuFault::ud());
                    return;
                }
                let off = self.calc_ea_offset(self.rm);
                if self.is_i286() && off > 0xFFFC {
                    let _ = self.mem_read16(databus, self.use_seg_id, 0xFFFF);
                    return;
                }
                let new_ip = self.mem_read16(databus, self.use_seg_id, off);
                let new_cs = self.mem_read16(databus, self.use_seg_id, off.wrapping_add(2));
                if self.faulted {
                    return;
                }
                self.far_jmp(databus, new_cs, new_ip);
                self.add_cycles_type(TimingType::JmpM32);
            }
            6 => {
                /* PUSH Ev (V30: PUSH SP pushes SP - 2; 80286: pushes original SP) */
                let oper1 = self.read_rm_16(databus, self.rm);
                if self.faulted {
                    return;
                }
                let val = if !self.is_i286() && self.mode == 0b11 && self.rm == REG_SP as u8 {
                    self.regs[REG_SP].wrapping_sub(2)
                } else {
                    oper1
                };
                self.push(databus, val);
                self.add_cycles_type_m(TimingType::PushR16, TimingType::PushM16);
            }
            _ => {
                if self.is_i286() {
                    self.raise_fault(databus, CpuFault::ud());
                    return;
                }
                #[cfg(debug_assertions)]
                log::warn!(
                    "V30 undefined 0xFF /7 at {:04X}:{:04X}",
                    self.seg_regs[REG_CS],
                    self.first_ip
                );
                self.add_cycles_type(TimingType::Nop);
            }
        }
    }
}
