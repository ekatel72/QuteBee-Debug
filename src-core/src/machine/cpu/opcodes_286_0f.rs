// SPDX-License-Identifier: GPL-2.0-or-later
//
// Intel 80286 Protected Mode instructions:
// - 0x63: ARPL
// - 0x0F 0x00: SLDT / STR / LLDT / LTR / VERR / VERW
// - 0x0F 0x01: SGDT / SIDT / LGDT / LIDT / SMSW / LMSW
// - 0x0F 0x02: LAR
// - 0x0F 0x03: LSL
// - 0x0F 0x05: LOADALL (undocumented 80286 instruction)
// - 0x0F 0x06: CLTS

use super::{
    cpu_state::Cpu,
    i286_types::{
        CpuFault, DescriptorTableReg, SegmentCache, MSW_TS, MSW_UPPER_ONES, SYS_TYPE_CALL_GATE,
        SYS_TYPE_LDT, SYS_TYPE_TASK_GATE, SYS_TYPE_TSS_AVAIL, SYS_TYPE_TSS_BUSY,
    },
};
use crate::machine::data_bus::DataBus;

#[allow(non_snake_case)]
impl Cpu {
    /// `0x63 ARPL r/m16, r16` (80286 Protected Mode only; `#UD` in Real Mode).
    pub fn x63_arpl(&mut self, databus: &mut DataBus) {
        if !self.is_protected_mode() {
            self.raise_fault(databus, CpuFault::ud());
            return;
        }
        self.mod_reg_rm(databus);
        let dst = self.read_rm_16(databus, self.rm);
        if self.faulted {
            return;
        }
        let src = self.modrm_reg_16(self.reg);
        if (dst & 3) < (src & 3) {
            self.zf = 1;
            let adjusted = (dst & !3) | (src & 3);
            self.write_rm_16(databus, self.rm, adjusted);
        } else {
            self.zf = 0;
        }
        self.add_cycles_m(10, 11);
    }

    /// `0x0F` two-byte opcode dispatcher for Intel 80286.
    pub(super) fn x0f_i286(&mut self, databus: &mut DataBus) {
        let sub = self.fetch_code_u8(databus);
        if self.faulted {
            return;
        }

        match sub {
            // --- Group 6: SLDT / STR / LLDT / LTR / VERR / VERW (Protected Mode only) ---
            0x00 => {
                if !self.is_protected_mode() {
                    self.raise_fault(databus, CpuFault::ud());
                    return;
                }
                self.mod_reg_rm(databus);
                if self.faulted {
                    return;
                }
                match self.reg {
                    0 => {
                        // SLDT r/m16
                        let val = self.ldtr;
                        self.write_rm_16(databus, self.rm, val);
                        self.add_cycles_m(2, 3);
                    }
                    1 => {
                        // STR r/m16
                        let val = self.tr;
                        self.write_rm_16(databus, self.rm, val);
                        self.add_cycles_m(2, 3);
                    }
                    2 => {
                        // LLDT r/m16 (CPL == 0)
                        if !self.check_cpl0(databus) {
                            return;
                        }
                        let sel = self.read_rm_16(databus, self.rm);
                        if self.faulted {
                            return;
                        }
                        let err_sel = sel & 0xFFFC;
                        if err_sel == 0 {
                            self.ldtr = 0;
                            self.ldtr_cache = SegmentCache::invalid();
                        } else {
                            if (sel & 0x0004) != 0 {
                                self.raise_fault(databus, CpuFault::gp(err_sel));
                                return;
                            }
                            let desc = match self.read_descriptor(databus, sel) {
                                Ok(d) => d,
                                Err(f) => {
                                    self.raise_fault(databus, f);
                                    return;
                                }
                            };
                            if !desc.is_system() || desc.sys_type() != SYS_TYPE_LDT {
                                self.raise_fault(databus, CpuFault::gp(err_sel));
                                return;
                            }
                            if !desc.is_present() {
                                self.raise_fault(databus, CpuFault::np(err_sel));
                                return;
                            }
                            self.ldtr = sel;
                            self.ldtr_cache = desc.to_cache();
                        }
                        self.add_cycles_m(17, 19);
                    }
                    3 => {
                        // LTR r/m16 (CPL == 0)
                        if !self.check_cpl0(databus) {
                            return;
                        }
                        let sel = self.read_rm_16(databus, self.rm);
                        if self.faulted {
                            return;
                        }
                        let err_sel = sel & 0xFFFC;
                        if err_sel == 0 || (sel & 0x0004) != 0 {
                            self.raise_fault(databus, CpuFault::gp(err_sel));
                            return;
                        }
                        let desc = match self.read_descriptor(databus, sel) {
                            Ok(d) => d,
                            Err(f) => {
                                self.raise_fault(databus, f);
                                return;
                            }
                        };
                        if !desc.is_system() || desc.sys_type() != SYS_TYPE_TSS_AVAIL {
                            self.raise_fault(databus, CpuFault::gp(err_sel));
                            return;
                        }
                        if !desc.is_present() {
                            self.raise_fault(databus, CpuFault::np(err_sel));
                            return;
                        }
                        // Mark TSS descriptor busy (type 1 -> 3) in GDT
                        let busy_access = desc.access | 0x02;
                        databus.write8(desc.phys_addr.wrapping_add(5) & 0xFF_FFFF, busy_access);
                        self.tr = sel;
                        self.tr_cache = SegmentCache {
                            base: desc.base & 0xFF_FFFF,
                            limit: desc.limit,
                            access: busy_access,
                            valid: true,
                        };
                        self.add_cycles_m(17, 19);
                    }
                    4 => {
                        // VERR r/m16
                        let sel = self.read_rm_16(databus, self.rm);
                        if self.faulted {
                            return;
                        }
                        self.zf = u8::from(self.verify_segment_access(databus, sel, false));
                        self.add_cycles_m(14, 16);
                    }
                    5 => {
                        // VERW r/m16
                        let sel = self.read_rm_16(databus, self.rm);
                        if self.faulted {
                            return;
                        }
                        self.zf = u8::from(self.verify_segment_access(databus, sel, true));
                        self.add_cycles_m(14, 16);
                    }
                    _ => {
                        self.raise_fault(databus, CpuFault::ud());
                    }
                }
            }

            // --- Group 7: SGDT / SIDT / LGDT / LIDT / SMSW / LMSW ---
            0x01 => {
                self.mod_reg_rm(databus);
                if self.faulted {
                    return;
                }
                match self.reg {
                    0 => {
                        // SGDT m48 (any mode, any CPL; mod == 3 -> #UD)
                        if self.mode == 3 {
                            self.raise_fault(databus, CpuFault::ud());
                            return;
                        }
                        let off = self.calc_ea_offset(self.rm);
                        let dtr = self.gdtr;
                        self.store_dtr(databus, off, dtr);
                        self.add_cycles(11);
                    }
                    1 => {
                        // SIDT m48 (any mode, any CPL; mod == 3 -> #UD)
                        if self.mode == 3 {
                            self.raise_fault(databus, CpuFault::ud());
                            return;
                        }
                        let off = self.calc_ea_offset(self.rm);
                        let dtr = self.idtr;
                        self.store_dtr(databus, off, dtr);
                        self.add_cycles(12);
                    }
                    2 => {
                        // LGDT m48 (CPL == 0 in PM; mod == 3 -> #UD)
                        if self.mode == 3 {
                            self.raise_fault(databus, CpuFault::ud());
                            return;
                        }
                        if !self.check_cpl0(databus) {
                            return;
                        }
                        let off = self.calc_ea_offset(self.rm);
                        if let Some(dtr) = self.load_dtr(databus, off) {
                            self.gdtr = dtr;
                        }
                        self.add_cycles(11);
                    }
                    3 => {
                        // LIDT m48 (CPL == 0 in PM; mod == 3 -> #UD)
                        if self.mode == 3 {
                            self.raise_fault(databus, CpuFault::ud());
                            return;
                        }
                        if !self.check_cpl0(databus) {
                            return;
                        }
                        let off = self.calc_ea_offset(self.rm);
                        if let Some(dtr) = self.load_dtr(databus, off) {
                            self.idtr = dtr;
                        }
                        self.add_cycles(12);
                    }
                    4 => {
                        // SMSW r/m16 (any mode, any CPL; upper 12 bits always 1 on 80286)
                        let val = self.msw | MSW_UPPER_ONES;
                        self.write_rm_16(databus, self.rm, val);
                        self.add_cycles_m(2, 3);
                    }
                    6 => {
                        // LMSW r/m16 (CPL == 0 in PM; cannot clear PE once set)
                        if !self.check_cpl0(databus) {
                            return;
                        }
                        let val = self.read_rm_16(databus, self.rm);
                        if self.faulted {
                            return;
                        }
                        self.msw = MSW_UPPER_ONES | (self.msw & 0x0001) | (val & 0x000F);
                        self.add_cycles_m(3, 6);
                    }
                    _ => {
                        self.raise_fault(databus, CpuFault::ud());
                    }
                }
            }

            // --- LAR r16, r/m16 (Protected Mode only) ---
            0x02 => {
                if !self.is_protected_mode() {
                    self.raise_fault(databus, CpuFault::ud());
                    return;
                }
                self.mod_reg_rm(databus);
                let sel = self.read_rm_16(databus, self.rm);
                if self.faulted {
                    return;
                }
                if let Some(access) = self.query_lar(databus, sel) {
                    self.zf = 1;
                    self.set_modrm_reg_16(self.reg, (access as u16) << 8);
                } else {
                    self.zf = 0;
                }
                self.add_cycles_m(14, 16);
            }

            // --- LSL r16, r/m16 (Protected Mode only) ---
            0x03 => {
                if !self.is_protected_mode() {
                    self.raise_fault(databus, CpuFault::ud());
                    return;
                }
                self.mod_reg_rm(databus);
                let sel = self.read_rm_16(databus, self.rm);
                if self.faulted {
                    return;
                }
                if let Some(limit) = self.query_lsl(databus, sel) {
                    self.zf = 1;
                    self.set_modrm_reg_16(self.reg, limit);
                } else {
                    self.zf = 0;
                }
                self.add_cycles_m(14, 16);
            }

            // --- LOADALL (0x0F 0x05, Intel 80286 undocumented) ---
            0x05 => {
                self.exec_loadall_286(databus);
            }

            // --- CLTS (0x0F 0x06, CPL == 0 in PM) ---
            0x06 => {
                if !self.check_cpl0(databus) {
                    return;
                }
                self.msw &= !MSW_TS;
                self.add_cycles(2);
            }

            // --- Any other 0x0F sub-opcode (including 386+ opcodes) raises #UD ---
            _ => {
                self.raise_fault(databus, CpuFault::ud());
            }
        }
    }

    fn store_dtr(&mut self, databus: &mut DataBus, off: u16, dtr: DescriptorTableReg) {
        let seg = self.use_seg_id;
        // Check 6-byte span up front so partial writes do not occur on limit fault.
        if off > 0xFFFA {
            self.mem_write16(databus, seg, 0xFFFF, 0);
            return;
        }
        let w0 = dtr.limit;
        let w1 = (dtr.base & 0xFFFF) as u16;
        // Intel 80286 writes 0xFF into the 6th byte of SGDT/SIDT (distinguishes 286 from 386).
        let w2 = 0xFF00 | (((dtr.base >> 16) & 0xFF) as u16);
        self.mem_write16(databus, seg, off, w0);
        self.mem_write16(databus, seg, off.wrapping_add(2), w1);
        self.mem_write16(databus, seg, off.wrapping_add(4), w2);
    }

    fn load_dtr(&mut self, databus: &mut DataBus, off: u16) -> Option<DescriptorTableReg> {
        let seg = self.use_seg_id;
        if off > 0xFFFA {
            let _ = self.mem_read16(databus, seg, 0xFFFF);
            return None;
        }
        let w0 = self.mem_read16(databus, seg, off);
        let w1 = self.mem_read16(databus, seg, off.wrapping_add(2));
        let w2 = self.mem_read16(databus, seg, off.wrapping_add(4));
        if self.faulted {
            return None;
        }
        Some(DescriptorTableReg {
            limit: w0,
            base: (w1 as u32) | (((w2 & 0x00FF) as u32) << 16),
        })
    }

    fn verify_segment_access(&self, databus: &mut DataBus, sel: u16, for_write: bool) -> bool {
        if (sel & 0xFFFC) == 0 {
            return false;
        }
        let Ok(desc) = self.read_descriptor(databus, sel) else {
            return false;
        };
        let cache = desc.to_cache();
        if cache.is_system() {
            return false;
        }
        let rpl = (sel & 3) as u8;
        if for_write {
            cache.is_writable() && self.cpl.max(rpl) <= cache.dpl()
        } else {
            cache.is_readable() && (cache.is_conforming() || self.cpl.max(rpl) <= cache.dpl())
        }
    }

    fn query_lar(&self, databus: &mut DataBus, sel: u16) -> Option<u8> {
        if (sel & 0xFFFC) == 0 {
            return None;
        }
        let desc = self.read_descriptor(databus, sel).ok()?;
        let rpl = (sel & 3) as u8;
        if desc.is_system() {
            let ok_type = matches!(
                desc.sys_type(),
                SYS_TYPE_TSS_AVAIL
                    | SYS_TYPE_LDT
                    | SYS_TYPE_TSS_BUSY
                    | SYS_TYPE_CALL_GATE
                    | SYS_TYPE_TASK_GATE
            );
            if !ok_type || self.cpl.max(rpl) > desc.dpl() {
                return None;
            }
        } else {
            let cache = desc.to_cache();
            if !cache.is_conforming() && self.cpl.max(rpl) > cache.dpl() {
                return None;
            }
        }
        Some(desc.access)
    }

    fn query_lsl(&self, databus: &mut DataBus, sel: u16) -> Option<u16> {
        if (sel & 0xFFFC) == 0 {
            return None;
        }
        let desc = self.read_descriptor(databus, sel).ok()?;
        let rpl = (sel & 3) as u8;
        if desc.is_system() {
            let ok_type = matches!(
                desc.sys_type(),
                SYS_TYPE_TSS_AVAIL | SYS_TYPE_LDT | SYS_TYPE_TSS_BUSY
            );
            if !ok_type || self.cpl.max(rpl) > desc.dpl() {
                return None;
            }
        } else {
            let cache = desc.to_cache();
            if !cache.is_conforming() && self.cpl.max(rpl) > cache.dpl() {
                return None;
            }
        }
        Some(desc.limit)
    }
}
