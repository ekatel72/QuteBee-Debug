// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust and modified from XTulator (`XTulator/cpu/cpu.c`).
// Original work: Copyright (C) 2020 Mike Chambers (GPL-2.0-or-later).

use super::{
    cpu_state::{
        Cpu, TimingType, REG_AH, REG_AL, REG_AX, REG_BP, REG_BX, REG_CS, REG_CX, REG_DI, REG_DS,
        REG_DX, REG_ES, REG_SI, REG_SP, REG_SS, REP_C, REP_E, REP_NC, REP_NE, REP_NONE,
    },
    i286_types::CpuFault,
};
use crate::machine::{data_bus::DataBus, CpuModel};

#[allow(non_snake_case)]
impl Cpu {
    #[inline]
    pub fn x2E(&mut self) {
        /* segment CS */
        self.set_use_seg_id(REG_CS);
        self.seg_override = true;
        self.add_cycles_type(TimingType::Override);
    }
    #[inline]
    pub fn x3E(&mut self) {
        /* segment DS */
        self.set_use_seg_id(REG_DS);
        self.seg_override = true;
        self.add_cycles_type(TimingType::Override);
    }
    #[inline]
    pub fn x26(&mut self) {
        /* segment ES */
        self.set_use_seg_id(REG_ES);
        self.seg_override = true;
        self.add_cycles_type(TimingType::Override);
    }
    #[inline]
    pub fn x36(&mut self) {
        /* segment SS */
        self.set_use_seg_id(REG_SS);
        self.seg_override = true;
        self.add_cycles_type(TimingType::Override);
    }
    #[inline]
    pub fn xF3(&mut self) {
        /* REP/REPE/REPZ */
        self.rep_type = REP_E;
        self.add_cycles_type(TimingType::Override);
    }
    #[inline]
    pub fn xF2(&mut self) {
        /* REPNE/REPNZ */
        self.rep_type = REP_NE;
        self.add_cycles_type(TimingType::Override);
    }
    #[inline]
    pub fn x64(&mut self) {
        /* 64 REPNC (NEC V30) */
        self.rep_type = REP_NC;
        self.add_cycles_type(TimingType::Override);
    }
    #[inline]
    pub fn x65(&mut self) {
        /* 65 REPC (NEC V30) */
        self.rep_type = REP_C;
        self.add_cycles_type(TimingType::Override);
    }
    #[inline]
    pub fn x00(&mut self, databus: &mut DataBus) {
        self.alu_rm8_r8(databus, Self::alu_add8);
    }
    #[inline]
    pub fn x01(&mut self, databus: &mut DataBus) {
        self.alu_rm16_r16(databus, Self::alu_add16);
    }
    #[inline]
    pub fn x02(&mut self, databus: &mut DataBus) {
        self.alu_r8_rm8(databus, Self::alu_add8);
    }
    #[inline]
    pub fn x03(&mut self, databus: &mut DataBus) {
        self.alu_r16_rm16(databus, Self::alu_add16);
    }
    #[inline]
    pub fn x04(&mut self, databus: &mut DataBus) {
        self.alu_al_imm8(databus, Self::alu_add8);
    }
    #[inline]
    pub fn x05(&mut self, databus: &mut DataBus) {
        self.alu_ax_imm16(databus, Self::alu_add16);
    }
    #[inline]
    pub fn x06(&mut self, databus: &mut DataBus) {
        /* 06 PUSH ES */
        let v = self.seg_regs[REG_ES];
        self.push(databus, v);
        self.add_cycles_type(TimingType::PushSeg);
    }
    #[inline]
    pub fn x07(&mut self, databus: &mut DataBus) {
        /* 07 POP ES */
        let v = self.pop(databus);
        if !self.faulted {
            self.load_data_or_stack_seg(databus, REG_ES, v);
        }
        self.add_cycles_type(TimingType::PopSeg);
    }
    #[inline]
    pub fn x08(&mut self, databus: &mut DataBus) {
        self.alu_rm8_r8(databus, Self::alu_or8);
    }
    #[inline]
    pub fn x09(&mut self, databus: &mut DataBus) {
        self.alu_rm16_r16(databus, Self::alu_or16);
    }
    #[inline]
    pub fn x0A(&mut self, databus: &mut DataBus) {
        self.alu_r8_rm8(databus, Self::alu_or8);
    }
    #[inline]
    pub fn x0B(&mut self, databus: &mut DataBus) {
        self.alu_r16_rm16(databus, Self::alu_or16);
    }
    #[inline]
    pub fn x0C(&mut self, databus: &mut DataBus) {
        self.alu_al_imm8(databus, Self::alu_or8);
    }
    #[inline]
    pub fn x0D(&mut self, databus: &mut DataBus) {
        self.alu_ax_imm16(databus, Self::alu_or16);
    }
    #[inline]
    pub fn x0E(&mut self, databus: &mut DataBus) {
        /* 0E PUSH CS */
        let v = self.seg_regs[REG_CS];
        self.push(databus, v);
        self.add_cycles_type(TimingType::PushSeg);
    }
    #[inline]
    pub fn x10(&mut self, databus: &mut DataBus) {
        self.alu_rm8_r8(databus, Self::alu_adc8);
    }
    #[inline]
    pub fn x11(&mut self, databus: &mut DataBus) {
        self.alu_rm16_r16(databus, Self::alu_adc16);
    }
    #[inline]
    pub fn x12(&mut self, databus: &mut DataBus) {
        self.alu_r8_rm8(databus, Self::alu_adc8);
    }
    #[inline]
    pub fn x13(&mut self, databus: &mut DataBus) {
        self.alu_r16_rm16(databus, Self::alu_adc16);
    }
    #[inline]
    pub fn x14(&mut self, databus: &mut DataBus) {
        self.alu_al_imm8(databus, Self::alu_adc8);
    }
    #[inline]
    pub fn x15(&mut self, databus: &mut DataBus) {
        self.alu_ax_imm16(databus, Self::alu_adc16);
    }
    #[inline]
    pub fn x16(&mut self, databus: &mut DataBus) {
        /* 16 PUSH SS */
        let v = self.seg_regs[REG_SS];
        self.push(databus, v);
        self.add_cycles_type(TimingType::PushSeg);
    }
    #[inline]
    pub fn x17(&mut self, databus: &mut DataBus) {
        /* 17 POP SS */
        let v = self.pop(databus);
        if !self.faulted && self.load_data_or_stack_seg(databus, REG_SS, v) {
            self.skip_intr = true;
        }
        self.add_cycles_type(TimingType::PopSeg);
    }
    #[inline]
    pub fn x18(&mut self, databus: &mut DataBus) {
        self.alu_rm8_r8(databus, Self::alu_sbb8);
    }
    #[inline]
    pub fn x19(&mut self, databus: &mut DataBus) {
        self.alu_rm16_r16(databus, Self::alu_sbb16);
    }
    #[inline]
    pub fn x1A(&mut self, databus: &mut DataBus) {
        self.alu_r8_rm8(databus, Self::alu_sbb8);
    }
    #[inline]
    pub fn x1B(&mut self, databus: &mut DataBus) {
        self.alu_r16_rm16(databus, Self::alu_sbb16);
    }
    #[inline]
    pub fn x1C(&mut self, databus: &mut DataBus) {
        self.alu_al_imm8(databus, Self::alu_sbb8);
    }
    #[inline]
    pub fn x1D(&mut self, databus: &mut DataBus) {
        self.alu_ax_imm16(databus, Self::alu_sbb16);
    }
    #[inline]
    pub fn x1E(&mut self, databus: &mut DataBus) {
        /* 1E PUSH DS */
        let v = self.seg_regs[REG_DS];
        self.push(databus, v);
        self.add_cycles_type(TimingType::PushSeg);
    }
    #[inline]
    pub fn x1F(&mut self, databus: &mut DataBus) {
        /* 1F POP DS */
        let v = self.pop(databus);
        if !self.faulted {
            self.load_data_or_stack_seg(databus, REG_DS, v);
        }
        self.add_cycles_type(TimingType::PopSeg);
    }
    #[inline]
    pub fn x20(&mut self, databus: &mut DataBus) {
        self.alu_rm8_r8(databus, Self::alu_and8);
    }
    #[inline]
    pub fn x21(&mut self, databus: &mut DataBus) {
        self.alu_rm16_r16(databus, Self::alu_and16);
    }
    #[inline]
    pub fn x22(&mut self, databus: &mut DataBus) {
        self.alu_r8_rm8(databus, Self::alu_and8);
    }
    #[inline]
    pub fn x23(&mut self, databus: &mut DataBus) {
        self.alu_r16_rm16(databus, Self::alu_and16);
    }
    #[inline]
    pub fn x24(&mut self, databus: &mut DataBus) {
        self.alu_al_imm8(databus, Self::alu_and8);
    }
    #[inline]
    pub fn x25(&mut self, databus: &mut DataBus) {
        self.alu_ax_imm16(databus, Self::alu_and16);
    }
    pub fn x27(&mut self) {
        /* 27 DAA */
        let old_al = self.reg8(REG_AL);
        let old_cf = self.cf;
        self.cf = 0;
        if (old_al & 0x0F) > 9 || self.af != 0 {
            let (new_al, carry) = old_al.overflowing_add(0x06);
            self.set_reg8(REG_AL, new_al);
            self.cf = if old_cf != 0 || carry { 1 } else { 0 };
            self.af = 1;
        } else {
            self.af = 0;
        }
        if old_al > 0x99 || old_cf != 0 {
            self.set_reg8(REG_AL, self.reg8(REG_AL).wrapping_add(0x60));
            self.cf = 1;
        } else {
            self.cf = 0;
        }
        self.flag_szp8(self.reg8(REG_AL));
        self.add_cycles_type(TimingType::Daa);
    }
    #[inline]
    pub fn x28(&mut self, databus: &mut DataBus) {
        self.alu_rm8_r8(databus, Self::alu_sub8);
    }
    #[inline]
    pub fn x29(&mut self, databus: &mut DataBus) {
        self.alu_rm16_r16(databus, Self::alu_sub16);
    }
    #[inline]
    pub fn x2A(&mut self, databus: &mut DataBus) {
        self.alu_r8_rm8(databus, Self::alu_sub8);
    }
    #[inline]
    pub fn x2B(&mut self, databus: &mut DataBus) {
        self.alu_r16_rm16(databus, Self::alu_sub16);
    }
    #[inline]
    pub fn x2C(&mut self, databus: &mut DataBus) {
        self.alu_al_imm8(databus, Self::alu_sub8);
    }
    #[inline]
    pub fn x2D(&mut self, databus: &mut DataBus) {
        self.alu_ax_imm16(databus, Self::alu_sub16);
    }
    pub fn x2F(&mut self) {
        /* 2F DAS */
        let old_al = self.reg8(REG_AL);
        let old_cf = self.cf;
        self.cf = 0;
        if (old_al & 0x0F) > 9 || self.af != 0 {
            let (new_al, borrow) = old_al.overflowing_sub(0x06);
            self.set_reg8(REG_AL, new_al);
            self.cf = if old_cf != 0 || borrow { 1 } else { 0 };
            self.af = 1;
        } else {
            self.af = 0;
        }
        if old_al > 0x99 || old_cf != 0 {
            self.set_reg8(REG_AL, self.reg8(REG_AL).wrapping_sub(0x60));
            self.cf = 1;
        }
        self.flag_szp8(self.reg8(REG_AL));
        self.add_cycles_type(TimingType::Das);
    }
    #[inline]
    pub fn x30(&mut self, databus: &mut DataBus) {
        self.alu_rm8_r8(databus, Self::alu_xor8);
    }
    #[inline]
    pub fn x31(&mut self, databus: &mut DataBus) {
        self.alu_rm16_r16(databus, Self::alu_xor16);
    }
    #[inline]
    pub fn x32(&mut self, databus: &mut DataBus) {
        self.alu_r8_rm8(databus, Self::alu_xor8);
    }
    #[inline]
    pub fn x33(&mut self, databus: &mut DataBus) {
        self.alu_r16_rm16(databus, Self::alu_xor16);
    }
    #[inline]
    pub fn x34(&mut self, databus: &mut DataBus) {
        self.alu_al_imm8(databus, Self::alu_xor8);
    }
    #[inline]
    pub fn x35(&mut self, databus: &mut DataBus) {
        self.alu_ax_imm16(databus, Self::alu_xor16);
    }
    pub fn x37(&mut self) {
        /* 37 AAA */
        if ((self.reg8(REG_AL) & 0x0F) > 9) || (self.af != 0) {
            self.regs[REG_AX] = self.regs[REG_AX].wrapping_add(0x0106);
            self.af = 1;
            self.cf = 1;
        } else {
            self.af = 0;
            self.cf = 0;
        }
        let al = self.reg8(REG_AL) & 0x0F;
        self.set_reg8(REG_AL, al);
        self.flag_szp8(al);
        self.add_cycles_type(TimingType::Aaa);
    }
    #[inline]
    pub fn x38(&mut self, databus: &mut DataBus) {
        /* 38 CMP Eb Gb */
        self.mod_reg_rm(databus);
        let lhs = self.read_rm_8(databus, self.rm);
        if self.faulted {
            return;
        }
        let rhs = self.modrm_reg_8(self.reg);
        self.flag_sub8(lhs, rhs);
        self.add_cycles_type_m(TimingType::AluRr8, TimingType::AluRm8);
    }
    #[inline]
    pub fn x39(&mut self, databus: &mut DataBus) {
        /* 39 CMP Ev Gv */
        self.mod_reg_rm(databus);
        let lhs = self.read_rm_16(databus, self.rm);
        if self.faulted {
            return;
        }
        let rhs = self.modrm_reg_16(self.reg);
        self.flag_sub16(lhs, rhs);
        self.add_cycles_type_m(TimingType::AluRr16, TimingType::AluRm16);
    }
    #[inline]
    pub fn x3A(&mut self, databus: &mut DataBus) {
        /* 3A CMP Gb Eb */
        self.mod_reg_rm(databus);
        let rhs = self.read_rm_8(databus, self.rm);
        if self.faulted {
            return;
        }
        let lhs = self.modrm_reg_8(self.reg);
        self.flag_sub8(lhs, rhs);
        self.add_cycles_type_m(TimingType::AluRr8, TimingType::AluRm8);
    }
    #[inline]
    pub fn x3B(&mut self, databus: &mut DataBus) {
        /* 3B CMP Gv Ev */
        self.mod_reg_rm(databus);
        let rhs = self.read_rm_16(databus, self.rm);
        if self.faulted {
            return;
        }
        let lhs = self.modrm_reg_16(self.reg);
        self.flag_sub16(lhs, rhs);
        self.add_cycles_type_m(TimingType::AluRr16, TimingType::AluRm16);
    }
    #[inline]
    pub fn x3C(&mut self, databus: &mut DataBus) {
        /* 3C CMP AL Ib */
        let rhs = self.fetch_code_u8(databus);
        if self.faulted {
            return;
        }
        let lhs = self.reg8(REG_AL);
        self.flag_sub8(lhs, rhs);
        self.add_cycles_type(TimingType::AluRi8);
    }
    #[inline]
    pub fn x3D(&mut self, databus: &mut DataBus) {
        /* 3D CMP AX Iv */
        let rhs = self.fetch_code_u16(databus);
        if self.faulted {
            return;
        }
        let lhs = self.regs[REG_AX];
        self.flag_sub16(lhs, rhs);
        self.add_cycles_type(TimingType::AluRi16);
    }
    pub fn x3F(&mut self) {
        /* 3F AAS */
        if ((self.reg8(REG_AL) & 0x0F) > 9) || (self.af == 1) {
            self.regs[REG_AX] = self.regs[REG_AX].wrapping_sub(6);
            let ah = self.reg8(REG_AH).wrapping_sub(1);
            self.set_reg8(REG_AH, ah);
            self.af = 1;
            self.cf = 1;
        } else {
            self.af = 0;
            self.cf = 0;
        }
        let al = self.reg8(REG_AL) & 0x0F;
        self.set_reg8(REG_AL, al);
        self.add_cycles_type(TimingType::Aas);
    }
    pub fn x60(&mut self, databus: &mut DataBus) {
        /* 60 PUSHA (80186+) */
        let old_sp = self.regs[REG_SP];
        let vals = [
            self.regs[REG_AX],
            self.regs[REG_CX],
            self.regs[REG_DX],
            self.regs[REG_BX],
            old_sp,
            self.regs[REG_BP],
            self.regs[REG_SI],
            self.regs[REG_DI],
        ];
        for v in vals {
            self.push(databus, v);
            if self.faulted {
                return;
            }
        }
        self.add_cycles_type(TimingType::Pusha);
    }
    pub fn x61(&mut self, databus: &mut DataBus) {
        /* 61 POPA (80186+) */
        let di = self.pop(databus);
        let si = self.pop(databus);
        let bp = self.pop(databus);
        let _skip_sp = self.pop(databus);
        let bx = self.pop(databus);
        let dx = self.pop(databus);
        let cx = self.pop(databus);
        let ax = self.pop(databus);
        if self.faulted {
            return;
        }
        self.regs[REG_DI] = di;
        self.regs[REG_SI] = si;
        self.regs[REG_BP] = bp;
        self.regs[REG_BX] = bx;
        self.regs[REG_DX] = dx;
        self.regs[REG_CX] = cx;
        self.regs[REG_AX] = ax;
        self.add_cycles_type(TimingType::Popa);
    }
    pub fn x62(&mut self, databus: &mut DataBus) {
        /* 62 BOUND / CHKIND Gv, Ev (V30 / 80186+) */
        self.mod_reg_rm(databus);
        if self.faulted {
            return;
        }
        if self.mode == 0b11 {
            if self.is_i286() {
                self.raise_fault(databus, CpuFault::ud());
            } else {
                self.add_cycles_type(TimingType::Nop);
            }
            return;
        }
        let off = self.calc_ea_offset(self.rm);
        if self.is_i286() && off > 0xFFFC {
            let _ = self.mem_read16(databus, self.use_seg_id, 0xFFFF);
            return;
        }
        let index = self.modrm_reg_16(self.reg) as i16;
        let lower = self.mem_read16(databus, self.use_seg_id, off) as i16;
        let upper = self.mem_read16(databus, self.use_seg_id, off.wrapping_add(2)) as i16;
        if self.faulted {
            return;
        }
        self.add_cycles_type(TimingType::Bound);
        if index < lower || index > upper {
            if self.is_i286() {
                self.raise_fault(databus, CpuFault::br());
            } else {
                self.int_call(databus, 5);
            }
        }
    }
    #[inline]
    pub fn x68(&mut self, databus: &mut DataBus) {
        /* 68 PUSH Iv (80186+) */
        let v = self.fetch_code_u16(databus);
        if !self.faulted {
            self.push(databus, v);
        }
        self.add_cycles_type(TimingType::PushImm);
    }
    pub fn x69(&mut self, databus: &mut DataBus) {
        /* 69 IMUL Gv Ev Iv (80186+) */
        self.mod_reg_rm(databus);
        let op1_raw = self.read_rm_16(databus, self.rm);
        let op2_raw = self.fetch_code_u16(databus);
        if self.faulted {
            return;
        }
        let op1 = op1_raw as i16 as i32;
        let op2 = op2_raw as i16 as i32;
        let prod = op1 * op2;
        let res16 = prod as i16;
        self.set_modrm_reg_16(self.reg, res16 as u16);
        let overflow = prod != res16 as i32;
        self.cf = overflow as u8;
        self.of = overflow as u8;
        self.add_cycles_type_m(TimingType::ImulRri16, TimingType::ImulRmi16);
    }
    #[inline]
    pub fn x6A(&mut self, databus: &mut DataBus) {
        /* 6A PUSH Ib (80186+) */
        let v = self.fetch_code_u8(databus);
        if !self.faulted {
            self.push(databus, Self::sign_ext(v) as u16);
        }
        self.add_cycles_type(TimingType::PushImm);
    }
    pub fn x6B(&mut self, databus: &mut DataBus) {
        /* 6B IMUL Gv Ev Ib (80186+) */
        self.mod_reg_rm(databus);
        let op1_raw = self.read_rm_16(databus, self.rm);
        let op2_raw = self.fetch_code_u8(databus);
        if self.faulted {
            return;
        }
        let op1 = op1_raw as i16 as i32;
        let op2 = op2_raw as i8 as i32;
        let prod = op1 * op2;
        let res16 = prod as i16;
        self.set_modrm_reg_16(self.reg, res16 as u16);
        let overflow = prod != res16 as i32;
        self.cf = overflow as u8;
        self.of = overflow as u8;
        self.add_cycles_type_m(TimingType::ImulRri8, TimingType::ImulRmi8);
    }
    pub fn x6C(&mut self, databus: &mut DataBus) {
        /* 6C INSB */
        if !self.check_iopl(databus) {
            return;
        }
        if self.rep_type != REP_NONE && self.regs[REG_CX] == 0 {
            self.add_rep_zero_cycles(TimingType::RepIns8Base);
            return;
        }
        let Some(phys) = self.translate_write(databus, REG_ES, self.regs[REG_DI], 1) else {
            return;
        };
        let z = databus.read_port_u8(self.regs[REG_DX]);
        self.refill_prefetch(databus);
        let addr = if self.cpu_model == CpuModel::V30 {
            phys & 0x0F_FFFF
        } else {
            phys
        };
        databus.write8(addr, z);
        if self.df != 0 {
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_sub(1);
        } else {
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_add(1);
        }
        self.add_string_cycles(TimingType::Ins8, TimingType::RepIns8Count);
        self.finish_rep_step(false);
    }
    pub fn x6D(&mut self, databus: &mut DataBus) {
        /* 6D INSW */
        if !self.check_iopl(databus) {
            return;
        }
        if self.rep_type != REP_NONE && self.regs[REG_CX] == 0 {
            self.add_rep_zero_cycles(TimingType::RepIns16Base);
            return;
        }
        if self.is_i286()
            && self
                .translate_write(databus, REG_ES, self.regs[REG_DI], 2)
                .is_none()
        {
            return;
        }
        let z = databus.read_port_u16(self.regs[REG_DX]);
        self.mem_write16(databus, REG_ES, self.regs[REG_DI], z);
        if self.faulted {
            return;
        }
        if self.df != 0 {
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_sub(2);
        } else {
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_add(2);
        }
        self.add_string_cycles(TimingType::Ins16, TimingType::RepIns16Count);
        self.finish_rep_step(false);
    }
    pub fn x6E(&mut self, databus: &mut DataBus) {
        /* 6E OUTSB */
        if !self.check_iopl(databus) {
            return;
        }
        if self.rep_type != REP_NONE && self.regs[REG_CX] == 0 {
            self.add_rep_zero_cycles(TimingType::RepOuts8Base);
            return;
        }
        let v = self.mem_read8(databus, self.use_seg_id, self.regs[REG_SI]);
        if self.faulted {
            return;
        }
        self.refill_prefetch(databus);
        databus.write_port_u8(self.regs[REG_DX], v);
        if self.df != 0 {
            self.regs[REG_SI] = self.regs[REG_SI].wrapping_sub(1);
        } else {
            self.regs[REG_SI] = self.regs[REG_SI].wrapping_add(1);
        }
        self.add_string_cycles(TimingType::Outs8, TimingType::RepOuts8Count);
        self.finish_rep_step(false);
    }
    pub fn x6F(&mut self, databus: &mut DataBus) {
        /* 6F OUTSW */
        if !self.check_iopl(databus) {
            return;
        }
        if self.rep_type != REP_NONE && self.regs[REG_CX] == 0 {
            self.add_rep_zero_cycles(TimingType::RepOuts16Base);
            return;
        }
        let v = self.mem_read16(databus, self.use_seg_id, self.regs[REG_SI]);
        if self.faulted {
            return;
        }
        self.refill_prefetch(databus);
        databus.write_port_u16(self.regs[REG_DX], v);
        if self.df != 0 {
            self.regs[REG_SI] = self.regs[REG_SI].wrapping_sub(2);
        } else {
            self.regs[REG_SI] = self.regs[REG_SI].wrapping_add(2);
        }
        self.add_string_cycles(TimingType::Outs16, TimingType::RepOuts16Count);
        self.finish_rep_step(false);
    }
    #[inline]
    pub fn x70(&mut self, d: &mut DataBus) {
        self.jcc(d, self.of != 0);
    }
    #[inline]
    pub fn x71(&mut self, d: &mut DataBus) {
        self.jcc(d, self.of == 0);
    }
    #[inline]
    pub fn x72(&mut self, d: &mut DataBus) {
        self.jcc(d, self.cf != 0);
    }
    #[inline]
    pub fn x73(&mut self, d: &mut DataBus) {
        self.jcc(d, self.cf == 0);
    }
    #[inline]
    pub fn x74(&mut self, d: &mut DataBus) {
        self.jcc(d, self.zf != 0);
    }
    #[inline]
    pub fn x75(&mut self, d: &mut DataBus) {
        self.jcc(d, self.zf == 0);
    }
    #[inline]
    pub fn x76(&mut self, d: &mut DataBus) {
        self.jcc(d, self.cf != 0 || self.zf != 0);
    }
    #[inline]
    pub fn x77(&mut self, d: &mut DataBus) {
        self.jcc(d, self.cf == 0 && self.zf == 0);
    }
    #[inline]
    pub fn x78(&mut self, d: &mut DataBus) {
        self.jcc(d, self.sf != 0);
    }
    #[inline]
    pub fn x79(&mut self, d: &mut DataBus) {
        self.jcc(d, self.sf == 0);
    }
    #[inline]
    pub fn x7A(&mut self, d: &mut DataBus) {
        self.jcc(d, self.pf != 0);
    }
    #[inline]
    pub fn x7B(&mut self, d: &mut DataBus) {
        self.jcc(d, self.pf == 0);
    }
    #[inline]
    pub fn x7C(&mut self, d: &mut DataBus) {
        self.jcc(d, self.sf != self.of);
    }
    #[inline]
    pub fn x7D(&mut self, d: &mut DataBus) {
        self.jcc(d, self.sf == self.of);
    }
    #[inline]
    pub fn x7E(&mut self, d: &mut DataBus) {
        self.jcc(d, self.sf != self.of || self.zf != 0);
    }
    #[inline]
    pub fn x7F(&mut self, d: &mut DataBus) {
        self.jcc(d, self.zf == 0 && self.sf == self.of);
    }

    #[inline]
    fn jcc(&mut self, databus: &mut DataBus, cond: bool) {
        let rel = Self::sign_ext(self.fetch_code_u8(databus)) as u16;
        if self.faulted {
            return;
        }
        if cond {
            self.ip = self.ip.wrapping_add(rel);
            self.flush_prefetch();
            self.add_cycles_type(TimingType::JccT);
        } else {
            self.add_cycles_type(TimingType::JccNt);
        }
    }
}
