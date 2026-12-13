// SPDX-License-Identifier: GPL-2.0-or-later
//
// NEC V30 (uPD70116) 0x0F two-byte extended instructions.
// Referenced from MAME (`devices/cpu/nec/necinstr.hxx`, `necmacro.h`).

use super::{
    cpu_state::{
        Cpu, TimingType, CYCLES_V30, REG_AL, REG_AX, REG_CL, REG_CS, REG_DI, REG_ES, REG_SI,
    },
    instruction_set::BYTE_REG_TABLE,
};
use crate::machine::data_bus::DataBus;

#[allow(non_snake_case)]
impl Cpu {
    pub fn x0F(&mut self, databus: &mut DataBus) {
        if self.is_i286() {
            self.x0f_i286(databus);
            return;
        }
        let sub = self.fetch_code_u8(databus);

        match sub {
            // --- Bit manipulation with CL (0x10..=0x17) ---
            0x10 => {
                // TEST1 r/m8, CL
                self.mod_reg_rm(databus);
                let val = self.read_rm_8(databus, self.rm);
                let bit = self.reg8(REG_CL) & 0x07;
                self.zf = ((val & (1u8 << bit)) == 0) as u8;
                self.cf = 0;
                self.of = 0;
                self.add_cycles_m(
                    CYCLES_V30[TimingType::Test1ClReg as usize],
                    CYCLES_V30[TimingType::Test1ClMem as usize],
                );
            }
            0x11 => {
                // TEST1 r/m16, CL
                self.mod_reg_rm(databus);
                let val = self.read_rm_16(databus, self.rm);
                let bit = self.reg8(REG_CL) & 0x0F;
                self.zf = ((val & (1u16 << bit)) == 0) as u8;
                self.cf = 0;
                self.of = 0;
                self.add_cycles_m(
                    CYCLES_V30[TimingType::Test1ClReg as usize],
                    CYCLES_V30[TimingType::Test1ClMem as usize],
                );
            }
            0x12 => {
                // CLR1 r/m8, CL
                self.mod_reg_rm(databus);
                let val = self.read_rm_8(databus, self.rm);
                let bit = self.reg8(REG_CL) & 0x07;
                self.write_rm_8(databus, self.rm, val & !(1u8 << bit));
                self.add_cycles_m(
                    CYCLES_V30[TimingType::Clr1ClReg as usize],
                    CYCLES_V30[TimingType::Clr1ClMem as usize],
                );
            }
            0x13 => {
                // CLR1 r/m16, CL
                self.mod_reg_rm(databus);
                let val = self.read_rm_16(databus, self.rm);
                let bit = self.reg8(REG_CL) & 0x0F;
                self.write_rm_16(databus, self.rm, val & !(1u16 << bit));
                self.add_cycles_m(
                    CYCLES_V30[TimingType::Clr1ClReg as usize],
                    CYCLES_V30[TimingType::Clr1ClMem as usize],
                );
            }
            0x14 => {
                // SET1 r/m8, CL
                self.mod_reg_rm(databus);
                let val = self.read_rm_8(databus, self.rm);
                let bit = self.reg8(REG_CL) & 0x07;
                self.write_rm_8(databus, self.rm, val | (1u8 << bit));
                self.add_cycles_m(
                    CYCLES_V30[TimingType::SetNot1ClReg as usize],
                    CYCLES_V30[TimingType::SetNot1ClMem as usize],
                );
            }
            0x15 => {
                // SET1 r/m16, CL
                self.mod_reg_rm(databus);
                let val = self.read_rm_16(databus, self.rm);
                let bit = self.reg8(REG_CL) & 0x0F;
                self.write_rm_16(databus, self.rm, val | (1u16 << bit));
                self.add_cycles_m(
                    CYCLES_V30[TimingType::SetNot1ClReg as usize],
                    CYCLES_V30[TimingType::SetNot1ClMem as usize],
                );
            }
            0x16 => {
                // NOT1 r/m8, CL
                self.mod_reg_rm(databus);
                let val = self.read_rm_8(databus, self.rm);
                let bit = self.reg8(REG_CL) & 0x07;
                self.write_rm_8(databus, self.rm, val ^ (1u8 << bit));
                self.add_cycles_m(
                    CYCLES_V30[TimingType::SetNot1ClReg as usize],
                    CYCLES_V30[TimingType::SetNot1ClMem as usize],
                );
            }
            0x17 => {
                // NOT1 r/m16, CL
                self.mod_reg_rm(databus);
                let val = self.read_rm_16(databus, self.rm);
                let bit = self.reg8(REG_CL) & 0x0F;
                self.write_rm_16(databus, self.rm, val ^ (1u16 << bit));
                self.add_cycles_m(
                    CYCLES_V30[TimingType::SetNot1ClReg as usize],
                    CYCLES_V30[TimingType::SetNot1ClMem as usize],
                );
            }

            // --- Bit manipulation with immediate (0x18..=0x1F) ---
            0x18 => {
                // TEST1 r/m8, imm3
                self.mod_reg_rm(databus);
                let val = self.read_rm_8(databus, self.rm);
                let bit = self.fetch_code_u8(databus) & 0x07;
                self.zf = ((val & (1u8 << bit)) == 0) as u8;
                self.cf = 0;
                self.of = 0;
                self.add_cycles_m(
                    CYCLES_V30[TimingType::Test1ImmReg as usize],
                    CYCLES_V30[TimingType::Test1ImmMem as usize],
                );
            }
            0x19 => {
                // TEST1 r/m16, imm4
                self.mod_reg_rm(databus);
                let val = self.read_rm_16(databus, self.rm);
                let bit = self.fetch_code_u8(databus) & 0x0F;
                self.zf = ((val & (1u16 << bit)) == 0) as u8;
                self.cf = 0;
                self.of = 0;
                self.add_cycles_m(
                    CYCLES_V30[TimingType::Test1ImmReg as usize],
                    CYCLES_V30[TimingType::Test1ImmMem as usize],
                );
            }
            0x1A => {
                // CLR1 r/m8, imm3
                self.mod_reg_rm(databus);
                let val = self.read_rm_8(databus, self.rm);
                let bit = self.fetch_code_u8(databus) & 0x07;
                self.write_rm_8(databus, self.rm, val & !(1u8 << bit));
                self.add_cycles_m(
                    CYCLES_V30[TimingType::Clr1ImmReg as usize],
                    CYCLES_V30[TimingType::Clr1ImmMem as usize],
                );
            }
            0x1B => {
                // CLR1 r/m16, imm4
                self.mod_reg_rm(databus);
                let val = self.read_rm_16(databus, self.rm);
                let bit = self.fetch_code_u8(databus) & 0x0F;
                self.write_rm_16(databus, self.rm, val & !(1u16 << bit));
                self.add_cycles_m(
                    CYCLES_V30[TimingType::Clr1ImmReg as usize],
                    CYCLES_V30[TimingType::Clr1ImmMem as usize],
                );
            }
            0x1C => {
                // SET1 r/m8, imm3
                self.mod_reg_rm(databus);
                let val = self.read_rm_8(databus, self.rm);
                let bit = self.fetch_code_u8(databus) & 0x07;
                self.write_rm_8(databus, self.rm, val | (1u8 << bit));
                self.add_cycles_m(
                    CYCLES_V30[TimingType::SetNot1ImmReg as usize],
                    CYCLES_V30[TimingType::SetNot1ImmMem as usize],
                );
            }
            0x1D => {
                // SET1 r/m16, imm4
                self.mod_reg_rm(databus);
                let val = self.read_rm_16(databus, self.rm);
                let bit = self.fetch_code_u8(databus) & 0x0F;
                self.write_rm_16(databus, self.rm, val | (1u16 << bit));
                self.add_cycles_m(
                    CYCLES_V30[TimingType::SetNot1ImmReg as usize],
                    CYCLES_V30[TimingType::SetNot1ImmMem as usize],
                );
            }
            0x1E => {
                // NOT1 r/m8, imm3
                self.mod_reg_rm(databus);
                let val = self.read_rm_8(databus, self.rm);
                let bit = self.fetch_code_u8(databus) & 0x07;
                self.write_rm_8(databus, self.rm, val ^ (1u8 << bit));
                self.add_cycles_m(
                    CYCLES_V30[TimingType::SetNot1ImmReg as usize],
                    CYCLES_V30[TimingType::SetNot1ImmMem as usize],
                );
            }
            0x1F => {
                // NOT1 r/m16, imm4
                self.mod_reg_rm(databus);
                let val = self.read_rm_16(databus, self.rm);
                let bit = self.fetch_code_u8(databus) & 0x0F;
                self.write_rm_16(databus, self.rm, val ^ (1u16 << bit));
                self.add_cycles_m(
                    CYCLES_V30[TimingType::SetNot1ImmReg as usize],
                    CYCLES_V30[TimingType::SetNot1ImmMem as usize],
                );
            }

            // --- Packed BCD string operations (0x20, 0x22, 0x26) ---
            0x20 => self.v30_add4s(databus),
            0x22 => self.v30_sub4s(databus, true),
            0x26 => self.v30_sub4s(databus, false),

            // --- BCD nibble rotate (0x28 ROL4, 0x2A ROR4) ---
            0x28 => {
                // ROL4 r/m8
                self.mod_reg_rm(databus);
                let tmp = self.read_rm_8(databus, self.rm);
                let al = self.reg8(REG_AL);
                let new_rm = (tmp << 4) | (al & 0x0F);
                let new_al = (al & 0xF0) | ((tmp >> 4) & 0x0F);
                self.set_reg8(REG_AL, new_al);
                self.write_rm_8(databus, self.rm, new_rm);
                self.add_cycles_m(
                    CYCLES_V30[TimingType::Rol4Reg as usize],
                    CYCLES_V30[TimingType::Rol4Mem as usize],
                );
            }
            0x2A => {
                // ROR4 r/m8
                self.mod_reg_rm(databus);
                let tmp = self.read_rm_8(databus, self.rm);
                let al = self.reg8(REG_AL);
                let new_rm = ((al & 0x0F) << 4) | ((tmp >> 4) & 0x0F);
                let new_al = (al & 0xF0) | (tmp & 0x0F);
                self.set_reg8(REG_AL, new_al);
                self.write_rm_8(databus, self.rm, new_rm);
                self.add_cycles_m(
                    CYCLES_V30[TimingType::Ror4Reg as usize],
                    CYCLES_V30[TimingType::Ror4Mem as usize],
                );
            }

            // --- Bitfield operations (0x31 INS reg, 0x33 EXT reg, 0x39 INS imm, 0x3B EXT imm) ---
            0x31 => {
                let modrm = self.fetch_code_u8(databus);
                let pos_reg = BYTE_REG_TABLE[(modrm & 0x07) as usize] as usize;
                let len_reg = BYTE_REG_TABLE[((modrm >> 3) & 0x07) as usize] as usize;
                let len = ((self.reg8(len_reg) & 0x0F) as u32) + 1;
                self.v30_ins_bitfield(databus, pos_reg, len);
                self.add_cycles(CYCLES_V30[TimingType::InsBitReg as usize]);
            }
            0x33 => {
                let modrm = self.fetch_code_u8(databus);
                let pos_reg = BYTE_REG_TABLE[(modrm & 0x07) as usize] as usize;
                let len_reg = BYTE_REG_TABLE[((modrm >> 3) & 0x07) as usize] as usize;
                let len = ((self.reg8(len_reg) & 0x0F) as u32) + 1;
                self.v30_ext_bitfield(databus, pos_reg, len);
                self.add_cycles(CYCLES_V30[TimingType::ExtBitReg as usize]);
            }
            0x39 => {
                let modrm = self.fetch_code_u8(databus);
                let imm = self.fetch_code_u8(databus);
                let pos_reg = BYTE_REG_TABLE[(modrm & 0x07) as usize] as usize;
                let len = ((imm & 0x0F) as u32) + 1;
                self.v30_ins_bitfield(databus, pos_reg, len);
                self.add_cycles(CYCLES_V30[TimingType::InsBitImm as usize]);
            }
            0x3B => {
                let modrm = self.fetch_code_u8(databus);
                let imm = self.fetch_code_u8(databus);
                let pos_reg = BYTE_REG_TABLE[(modrm & 0x07) as usize] as usize;
                let len = ((imm & 0x0F) as u32) + 1;
                self.v30_ext_bitfield(databus, pos_reg, len);
                self.add_cycles(CYCLES_V30[TimingType::ExtBitImm as usize]);
            }

            // --- BRKEM imm8 (8080 emulation mode: out of scope for PC-9801VX21) ---
            0xFF => {
                let vec_num = self.fetch_code_u8(databus);
                log::warn!(
                    "V30 BRKEM {:02X}h at {:04X}:{:04X} (8080 emulation mode unsupported)",
                    vec_num,
                    self.seg_regs[REG_CS],
                    self.first_ip
                );
                self.add_cycles(CYCLES_V30[TimingType::Brkem as usize]);
            }

            // --- Unknown 0x0F sub-opcode (V30 has no #UD / INT 6) ---
            _ => {
                #[cfg(debug_assertions)]
                log::warn!(
                    "V30 unknown 0x0F {:02X} ({}) at {:04X}:{:04X}",
                    sub,
                    Self::describe_0f_opcode(sub),
                    self.seg_regs[REG_CS],
                    self.first_ip
                );
                self.add_cycles(CYCLES_V30[TimingType::Nop as usize]);
            }
        }
    }

    fn v30_add4s(&mut self, databus: &mut DataBus) {
        // ES:[DI] = ES:[DI] + DS:[SI] (packed BCD, CL digits => (CL+1)/2 bytes)
        // Note: SI and DI registers are NOT modified by ADD4S.
        let count = (self.reg8(REG_CL) as usize).div_ceil(2);
        let mut si = self.regs[REG_SI];
        let mut di = self.regs[REG_DI];
        self.zf = 1;
        self.cf = 0;
        self.add_cycles(CYCLES_V30[TimingType::Bcd4sBase as usize]);

        for _ in 0..count {
            self.add_cycles(CYCLES_V30[TimingType::Bcd4sByte as usize]);
            let src = databus.read_segment_u8(self.use_seg, si);
            let dst = databus.read_segment_u8(self.seg_regs[REG_ES], di);
            let v1 = ((src >> 4) as u16) * 10 + ((src & 0x0F) as u16);
            let v2 = ((dst >> 4) as u16) * 10 + ((dst & 0x0F) as u16);
            let sum = v1 + v2 + (self.cf as u16);
            self.cf = (sum > 99) as u8;
            let rem = sum % 100;
            let bcd = (((rem / 10) << 4) | (rem % 10)) as u8;
            self.mem_write8(databus, REG_ES, di, bcd);
            if bcd != 0 {
                self.zf = 0;
            }
            si = si.wrapping_add(1);
            di = di.wrapping_add(1);
        }
    }

    fn v30_sub4s(&mut self, databus: &mut DataBus, write_back: bool) {
        // SUB4S (write_back=true) / CMP4S (write_back=false):
        // ES:[DI] - DS:[SI] (packed BCD, (CL+1)/2 bytes). SI/DI are NOT modified.
        let count = (self.reg8(REG_CL) as usize).div_ceil(2);
        let mut si = self.regs[REG_SI];
        let mut di = self.regs[REG_DI];
        self.zf = 1;
        self.cf = 0;
        self.add_cycles(CYCLES_V30[TimingType::Bcd4sBase as usize]);

        for _ in 0..count {
            self.add_cycles(CYCLES_V30[TimingType::Bcd4sByte as usize]);
            let dst = databus.read_segment_u8(self.seg_regs[REG_ES], di);
            let src = databus.read_segment_u8(self.use_seg, si);
            let v1 = ((dst >> 4) as i32) * 10 + ((dst & 0x0F) as i32);
            let v2 = ((src >> 4) as i32) * 10 + ((src & 0x0F) as i32) + (self.cf as i32);
            let diff = if v1 < v2 {
                self.cf = 1;
                (v1 + 100 - v2).rem_euclid(100)
            } else {
                self.cf = 0;
                (v1 - v2).rem_euclid(100)
            };
            let bcd = (((diff / 10) << 4) | (diff % 10)) as u8;
            if write_back {
                self.mem_write8(databus, REG_ES, di, bcd);
            }
            if bcd != 0 {
                self.zf = 0;
            }
            si = si.wrapping_add(1);
            di = di.wrapping_add(1);
        }
    }

    fn v30_ins_bitfield(&mut self, databus: &mut DataBus, pos_reg: usize, len: u32) {
        // Insert `len` (1..=16) LSBs of AX into ES:[DI] starting at bit `pos` (0..=15).
        let pos = (self.reg8(pos_reg) & 0x0F) as u32;
        let mask = (1u32 << len) - 1;
        let src_bits = (self.regs[REG_AX] as u32) & mask;

        let mut w0 = databus.read_segment_u16(self.seg_regs[REG_ES], self.regs[REG_DI]) as u32;
        let lo_mask = (mask << pos) & 0xFFFF;
        w0 = (w0 & !lo_mask) | ((src_bits << pos) & 0xFFFF);
        self.mem_write16(databus, REG_ES, self.regs[REG_DI], w0 as u16);

        if pos + len > 15 {
            self.regs[REG_DI] = self.regs[REG_DI].wrapping_add(2);
            let rem = (pos + len) - 16;
            if rem > 0 {
                let hi_mask = (1u32 << rem) - 1;
                let mut w1 =
                    databus.read_segment_u16(self.seg_regs[REG_ES], self.regs[REG_DI]) as u32;
                w1 = (w1 & !hi_mask) | ((src_bits >> (16 - pos)) & hi_mask);
                self.mem_write16(databus, REG_ES, self.regs[REG_DI], w1 as u16);
            }
        }
        self.set_reg8(pos_reg, ((pos + len) & 0x0F) as u8);
    }

    fn v30_ext_bitfield(&mut self, databus: &mut DataBus, pos_reg: usize, len: u32) {
        // Extract `len` (1..=16) bits from use_seg:[SI] starting at bit `pos` (0..=15) into AX.
        let pos = (self.reg8(pos_reg) & 0x0F) as u32;
        let mask = (1u32 << len) - 1;

        let mut val = (databus.read_segment_u16(self.use_seg, self.regs[REG_SI]) as u32) >> pos;
        if pos + len > 15 {
            self.regs[REG_SI] = self.regs[REG_SI].wrapping_add(2);
            if pos + len > 16 {
                let w1 = databus.read_segment_u16(self.use_seg, self.regs[REG_SI]) as u32;
                val |= w1 << (16 - pos);
            }
        }
        self.regs[REG_AX] = (val & mask) as u16;
        self.set_reg8(pos_reg, ((pos + len) & 0x0F) as u8);
    }

    #[cfg(debug_assertions)]
    fn describe_0f_opcode(second: u8) -> &'static str {
        match second {
            0x00 => "SLDT/STR/LLDT/LTR/VERR/VERW (286 protected)",
            0x01 => "SGDT/SIDT/LGDT/LIDT/SMSW/LMSW (286 protected)",
            0x02 => "LAR (286 protected)",
            0x03 => "LSL (286 protected)",
            0x06 => "CLTS (286 protected)",
            0x08 => "INVD (486)",
            0x09 => "WBINVD (486)",
            0x0B => "UD2",
            0x20..=0x23 => "MOV CR/DR/TR (386)",
            0x30 => "WRMSR (Pentium)",
            0x31 => "RDTSC (Pentium)",
            0x32 => "RDMSR (Pentium)",
            0x33 => "RDPMC (Pentium)",
            0x80..=0x8F => "Jcc near (386)",
            0x90..=0x9F => "SETcc (386)",
            0xA0..=0xA3 => "PUSH FS/POP FS/CPUID/BT (386)",
            0xA4..=0xA7 => "SHLD/SHRD (386)",
            0xA8..=0xAB => "PUSH GS/POP GS/RSM/BS (386)",
            0xAC..=0xAF => "SHRD/IMUL/CMPSx/SCASx (386)",
            0xB0..=0xB7 => "CMPXCHG/XADD (486)",
            0xB8..=0xBF => "BSF/BSR/MOVZX/MOVSX (386)",
            0xC0..=0xC1 => "XADD (486)",
            0xC8..=0xCF => "BSWAP (486)",
            _ => "unknown 0x0F sub-opcode",
        }
    }
}
