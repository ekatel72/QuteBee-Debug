// SPDX-License-Identifier: GPL-2.0-or-later
//
// Intel 80286 memory segmentation, 6-byte prefetch queue interface,
// Protected Mode descriptor/gate/task-switch/exception engine, and LOADALL (0F 05).

use super::{
    cpu_state::{
        Cpu, CpuRegPatch, TimingType, CPU_PATCH_AX, CPU_PATCH_BP, CPU_PATCH_BX, CPU_PATCH_CS,
        CPU_PATCH_CX, CPU_PATCH_DI, CPU_PATCH_DS, CPU_PATCH_DX, CPU_PATCH_ES, CPU_PATCH_FLAGS,
        CPU_PATCH_IP, CPU_PATCH_SI, CPU_PATCH_SP, CPU_PATCH_SS, REG_AX, REG_BP, REG_BX, REG_CS,
        REG_CX, REG_DI, REG_DS, REG_DX, REG_ES, REG_SI, REG_SP, REG_SS,
    },
    i286_types::{
        CpuFault, CpuModel, DescriptorTableReg, RawDescriptor, SegmentCache, EXC_DF,
        I286_MAX_INST_LEN, MSW_PE, MSW_TS, MSW_UPPER_ONES, SYS_TYPE_CALL_GATE, SYS_TYPE_INT_GATE,
        SYS_TYPE_LDT, SYS_TYPE_TASK_GATE, SYS_TYPE_TRAP_GATE, SYS_TYPE_TSS_AVAIL,
        SYS_TYPE_TSS_BUSY,
    },
};
use crate::machine::data_bus::DataBus;

impl Cpu {
    #[inline]
    pub fn flush_prefetch(&mut self) {
        self.prefetch.flush();
    }

    #[inline]
    pub fn refill_prefetch(&mut self, databus: &mut DataBus) {
        let ip = self.ip;
        if self.cpu_model == CpuModel::V30 {
            let cs_base = (self.seg_regs[REG_CS] as u32) << 4;
            self.prefetch.refill(cs_base, 0xFFFF, ip, false, |phys| {
                databus.read8_fetch(phys & 0x0F_FFFF)
            });
            return;
        }
        let cs = self.seg_cache[REG_CS];
        let pm = self.is_protected_mode();
        self.prefetch
            .refill(cs.base, cs.limit, ip, pm, |phys| databus.read8_fetch(phys));
    }

    #[inline]
    pub fn is_protected_mode(&self) -> bool {
        self.cpu_model == CpuModel::I286 && (self.msw & MSW_PE) != 0
    }

    /// Atomically applies a debugger `CpuRegPatch`, keeping hidden 80286 segment caches,
    /// CPL, REP continuation state, and the 6-byte prefetch queue consistent.
    pub fn apply_patch(
        &mut self,
        databus: &mut DataBus,
        patch: &CpuRegPatch,
    ) -> Result<(), String> {
        let mask = patch.mask;
        if mask == 0 {
            return Ok(());
        }

        let pm = self.is_protected_mode();
        let seg_specs: [(u32, usize, u16); 4] = [
            (CPU_PATCH_ES, REG_ES, patch.es),
            (CPU_PATCH_CS, REG_CS, patch.cs),
            (CPU_PATCH_SS, REG_SS, patch.ss),
            (CPU_PATCH_DS, REG_DS, patch.ds),
        ];

        // Phase 1: Validate all requested segment selectors before mutating any state.
        let mut resolved_caches: [Option<(u16, SegmentCache)>; 4] = [None; 4];
        for (bit, seg_id, sel) in seg_specs {
            if (mask & bit) != 0 {
                let cache = if pm {
                    self.resolve_pm_segment_for_debugger(databus, seg_id, sel)?
                } else {
                    SegmentCache::real_mode(sel)
                };
                resolved_caches[seg_id] = Some((sel, cache));
            }
        }

        // Phase 2: Commit all validated changes.
        if (mask & CPU_PATCH_AX) != 0 {
            self.regs[REG_AX] = patch.ax;
        }
        if (mask & CPU_PATCH_BX) != 0 {
            self.regs[REG_BX] = patch.bx;
        }
        if (mask & CPU_PATCH_CX) != 0 {
            self.regs[REG_CX] = patch.cx;
        }
        if (mask & CPU_PATCH_DX) != 0 {
            self.regs[REG_DX] = patch.dx;
        }
        if (mask & CPU_PATCH_SP) != 0 {
            self.regs[REG_SP] = patch.sp;
        }
        if (mask & CPU_PATCH_BP) != 0 {
            self.regs[REG_BP] = patch.bp;
        }
        if (mask & CPU_PATCH_SI) != 0 {
            self.regs[REG_SI] = patch.si;
        }
        if (mask & CPU_PATCH_DI) != 0 {
            self.regs[REG_DI] = patch.di;
        }

        let mut code_ptr_changed = false;
        for (seg_id, entry) in resolved_caches.into_iter().enumerate() {
            if let Some((sel, cache)) = entry {
                self.seg_regs[seg_id] = sel;
                self.seg_cache[seg_id] = cache;
                if seg_id == REG_CS {
                    if pm {
                        self.cpl = (sel & 3) as u8;
                    }
                    code_ptr_changed = true;
                }
            }
        }

        if (mask & CPU_PATCH_IP) != 0 {
            self.ip = patch.ip;
            code_ptr_changed = true;
        }

        if code_ptr_changed {
            self.first_ip = self.ip;
            self.rep_resume = None;
            self.flush_prefetch();
        }

        if (mask & CPU_PATCH_FLAGS) != 0 {
            if pm {
                // Debugger privilege: allow updating IF/IOPL/NT regardless of current CPL.
                self.parse_flags_word_pm(patch.flags, 0, 3);
            } else {
                self.parse_flags_word(patch.flags);
            }
            self.trap_toggle = false;
        }

        Ok(())
    }

    #[inline]
    pub(crate) fn fetch_code_u8(&mut self, databus: &mut DataBus) -> u8 {
        if self.cpu_model == CpuModel::V30 {
            let cs_base = (self.seg_regs[REG_CS] as u32) << 4;
            let ip = self.ip;
            let b = self
                .prefetch
                .pop(cs_base, 0xFFFF, ip, false, |phys| {
                    databus.read8_fetch(phys & 0x0F_FFFF)
                })
                .unwrap_or(0);
            self.ip = self.ip.wrapping_add(1);
            return b;
        }
        if self.faulted {
            return 0;
        }
        if self.inst_len >= I286_MAX_INST_LEN {
            self.raise_fault(databus, CpuFault::gp(0));
            return 0;
        }
        let cs = self.seg_cache[REG_CS];
        let pm = self.is_protected_mode();
        let ip = self.ip;
        match self
            .prefetch
            .pop(cs.base, cs.limit, ip, pm, |phys| databus.read8_fetch(phys))
        {
            Some(b) => {
                self.ip = self.ip.wrapping_add(1);
                self.inst_len = self.inst_len.saturating_add(1);
                b
            }
            None => {
                self.raise_fault(databus, CpuFault::gp(0));
                0
            }
        }
    }

    /// Fetches a little-endian 16-bit word from the instruction stream at `CS:IP`.
    #[inline]
    pub(crate) fn fetch_code_u16(&mut self, databus: &mut DataBus) -> u16 {
        let lo = self.fetch_code_u8(databus) as u16;
        if self.faulted {
            return 0;
        }
        let hi = self.fetch_code_u8(databus) as u16;
        lo | (hi << 8)
    }

    /// Raises an 80286 fault: rewinds `IP` to `first_ip`, rolls back `SP` to `fault_restore_sp`,
    /// marks `faulted = true`, and delivers the exception vector (with `#DF` / Triple Fault handling).
    pub(crate) fn raise_fault(&mut self, databus: &mut DataBus, fault: CpuFault) {
        if self.faulted {
            return;
        }
        self.faulted = true;
        self.rep_resume = None;
        self.ip = self.first_ip;
        self.regs[REG_SP] = self.fault_restore_sp;
        self.deliver_exception_chain(databus, fault, false);
    }

    fn raise_task_switch_fault(&mut self, databus: &mut DataBus, err: TaskSwitchError) {
        if err.in_new_task {
            if self.faulted {
                return;
            }
            self.faulted = true;
            self.rep_resume = None;
            self.deliver_exception_chain(databus, err.fault, false);
        } else {
            self.raise_fault(databus, err.fault);
        }
    }

    /// Delivers a hardware IRQ from PIC (or single-step trap `INT 1`).
    pub(crate) fn deliver_hardware_int(
        &mut self,
        databus: &mut DataBus,
        vector: u8,
        external: bool,
    ) {
        // If interrupting mid-REP on 80286, return IP must point to the REP prefix.
        if let Some(resume) = self.rep_resume.take() {
            self.ip = resume.first_ip;
        }
        self.hlt_state = false;
        if self.cpu_model == CpuModel::V30 {
            self.int_call(databus, vector);
            return;
        }
        self.deliver_exception_chain(databus, CpuFault::new(vector), external);
    }

    #[inline]
    pub(super) fn translate_read(
        &mut self,
        databus: &mut DataBus,
        seg_id: usize,
        offset: u16,
        size: u16,
    ) -> Option<u32> {
        if self.faulted {
            return None;
        }
        if self.cpu_model == CpuModel::V30 {
            let base = (self.seg_regs[seg_id] as u32) << 4;
            return Some((base + (offset as u32)) & 0x0F_FFFF);
        }
        let cache = self.seg_cache[seg_id];
        if self.is_protected_mode() {
            if !cache.valid
                || !cache.is_present()
                || !cache.is_readable()
                || !cache.check_limit(offset, size)
            {
                self.raise_fault(databus, Self::seg_fault(seg_id));
                return None;
            }
        } else if !cache.check_limit(offset, size) {
            // 80286 Real Mode: 16-bit access at offset 0xFFFF (or beyond LOADALL limit) faults.
            self.raise_fault(databus, Self::seg_fault(seg_id));
            return None;
        }
        Some((cache.base.wrapping_add(offset as u32)) & 0xFF_FFFF)
    }

    #[inline]
    pub(super) fn translate_write(
        &mut self,
        databus: &mut DataBus,
        seg_id: usize,
        offset: u16,
        size: u16,
    ) -> Option<u32> {
        if self.faulted {
            return None;
        }
        if self.cpu_model == CpuModel::V30 {
            let base = (self.seg_regs[seg_id] as u32) << 4;
            return Some((base + (offset as u32)) & 0x0F_FFFF);
        }
        let cache = self.seg_cache[seg_id];
        if self.is_protected_mode() {
            if !cache.valid
                || !cache.is_present()
                || !cache.is_writable()
                || !cache.check_limit(offset, size)
            {
                self.raise_fault(databus, Self::seg_fault(seg_id));
                return None;
            }
        } else if !cache.check_limit(offset, size) {
            self.raise_fault(databus, Self::seg_fault(seg_id));
            return None;
        }
        Some((cache.base.wrapping_add(offset as u32)) & 0xFF_FFFF)
    }

    #[inline]
    pub(super) fn mem_read8(&mut self, databus: &mut DataBus, seg_id: usize, offset: u16) -> u8 {
        match self.translate_read(databus, seg_id, offset, 1) {
            Some(phys) => databus.read8(phys),
            None => 0,
        }
    }

    #[inline]
    pub(super) fn mem_read16(&mut self, databus: &mut DataBus, seg_id: usize, offset: u16) -> u16 {
        if self.cpu_model == CpuModel::V30 {
            let base = (self.seg_regs[seg_id] as u32) << 4;
            if offset == 0xFFFF {
                let lo = databus.read8((base + 0xFFFF) & 0x0F_FFFF) as u16;
                let hi = databus.read8(base & 0x0F_FFFF) as u16;
                return lo | (hi << 8);
            }
            let lo_addr = (base + offset as u32) & 0x0F_FFFF;
            if lo_addr == 0x0F_FFFF {
                let lo = databus.read8(0x0F_FFFF) as u16;
                let hi = databus.read8(0x00_0000) as u16;
                return lo | (hi << 8);
            }
            return databus.read16(lo_addr);
        }
        match self.translate_read(databus, seg_id, offset, 2) {
            Some(phys) => databus.read16(phys),
            None => 0,
        }
    }

    #[inline]
    pub(super) fn mem_write8(
        &mut self,
        databus: &mut DataBus,
        seg_id: usize,
        offset: u16,
        value: u8,
    ) {
        if let Some(phys) = self.translate_write(databus, seg_id, offset, 1) {
            // BIU/BCU refills the 6-byte prefetch queue before the data write hits memory,
            // matching real NEC V30 & Intel 80286 self-modifying code / prefetch-length behavior.
            self.refill_prefetch(databus);
            let addr = if self.cpu_model == CpuModel::V30 {
                phys & 0x0F_FFFF
            } else {
                phys
            };
            databus.write8(addr, value);
        }
    }

    #[inline]
    pub(super) fn mem_write16(
        &mut self,
        databus: &mut DataBus,
        seg_id: usize,
        offset: u16,
        value: u16,
    ) {
        if self.cpu_model == CpuModel::V30 {
            self.refill_prefetch(databus);
            let base = (self.seg_regs[seg_id] as u32) << 4;
            if offset == 0xFFFF {
                databus.write8((base + 0xFFFF) & 0x0F_FFFF, value as u8);
                databus.write8(base & 0x0F_FFFF, (value >> 8) as u8);
                return;
            }
            let lo_addr = (base + offset as u32) & 0x0F_FFFF;
            if lo_addr == 0x0F_FFFF {
                databus.write8(0x0F_FFFF, value as u8);
                databus.write8(0x00_0000, (value >> 8) as u8);
            } else {
                databus.write16(lo_addr, value);
            }
            return;
        }
        if let Some(phys) = self.translate_write(databus, seg_id, offset, 2) {
            self.refill_prefetch(databus);
            databus.write16(phys, value);
        }
    }

    #[inline]
    pub(super) fn check_cpl0(&mut self, databus: &mut DataBus) -> bool {
        if self.is_protected_mode() && self.cpl != 0 {
            self.raise_fault(databus, CpuFault::gp(0));
            return false;
        }
        true
    }

    #[inline]
    pub(super) fn check_iopl(&mut self, databus: &mut DataBus) -> bool {
        if self.is_protected_mode() && self.cpl > self.iopl {
            self.raise_fault(databus, CpuFault::gp(0));
            return false;
        }
        true
    }

    /// Reads an 8-byte descriptor from GDT (`TI=0`) or LDT (`TI=1`).
    /// Does not check null selector; caller handles `(selector & 0xFFFC) == 0`.
    pub(super) fn read_descriptor(
        &self,
        databus: &mut DataBus,
        selector: u16,
    ) -> Result<RawDescriptor, CpuFault> {
        let err_sel = selector & 0xFFFC;
        let idx_off = (selector & 0xFFF8) as u32;
        let is_ldt = (selector & 0x0004) != 0;

        let (table_base, table_limit) = if is_ldt {
            if !self.ldtr_cache.valid || !self.ldtr_cache.is_present() {
                return Err(CpuFault::gp(err_sel));
            }
            (self.ldtr_cache.base, self.ldtr_cache.limit as u32)
        } else {
            (self.gdtr.base, self.gdtr.limit as u32)
        };

        if idx_off + 7 > table_limit {
            return Err(CpuFault::gp(err_sel));
        }

        let phys = (table_base.wrapping_add(idx_off)) & 0xFF_FFFF;
        let bytes = Self::read_phys_bytes8(databus, phys);
        Ok(RawDescriptor::from_bytes(bytes, phys))
    }

    /// Marks the Accessed bit (`bit 0`) on a non-system code/data descriptor in memory.
    #[inline]
    pub(super) fn mark_descriptor_accessed(databus: &mut DataBus, desc: &mut RawDescriptor) {
        if (desc.access & 0x01) == 0 {
            desc.access |= 0x01;
            databus.write8(desc.phys_addr.wrapping_add(5) & 0xFF_FFFF, desc.access);
        }
    }

    /// Loads `DS`, `ES`, or `SS` (NOT `CS`). Updates both selector and hidden descriptor cache.
    pub(super) fn load_data_or_stack_seg(
        &mut self,
        databus: &mut DataBus,
        seg_id: usize,
        selector: u16,
    ) -> bool {
        if self.faulted {
            return false;
        }
        if !self.is_protected_mode() {
            self.seg_regs[seg_id] = selector;
            self.seg_cache[seg_id] = SegmentCache::real_mode(selector);
            if seg_id == REG_CS {
                self.flush_prefetch();
            }
            return true;
        }

        let is_null = (selector & 0xFFFC) == 0;
        let err_sel = selector & 0xFFFC;
        let rpl = (selector & 3) as u8;

        if seg_id == REG_SS {
            if is_null {
                self.raise_fault(databus, CpuFault::gp(0));
                return false;
            }
            let mut desc = match self.read_descriptor(databus, selector) {
                Ok(d) => d,
                Err(f) => {
                    self.raise_fault(databus, f);
                    return false;
                }
            };
            let cache = desc.to_cache();
            if rpl != self.cpl || !cache.is_writable() || cache.dpl() != self.cpl {
                self.raise_fault(databus, CpuFault::gp(err_sel));
                return false;
            }
            if !cache.is_present() {
                self.raise_fault(databus, CpuFault::ss(err_sel));
                return false;
            }
            Self::mark_descriptor_accessed(databus, &mut desc);
            self.seg_regs[REG_SS] = selector;
            self.seg_cache[REG_SS] = desc.to_cache();
            return true;
        }

        if is_null {
            self.seg_regs[seg_id] = selector;
            self.seg_cache[seg_id] = SegmentCache::invalid();
            return true;
        }

        let mut desc = match self.read_descriptor(databus, selector) {
            Ok(d) => d,
            Err(f) => {
                self.raise_fault(databus, f);
                return false;
            }
        };
        let cache = desc.to_cache();
        if cache.is_system() || !cache.is_readable() {
            self.raise_fault(databus, CpuFault::gp(err_sel));
            return false;
        }
        if !cache.is_conforming() && self.cpl.max(rpl) > cache.dpl() {
            self.raise_fault(databus, CpuFault::gp(err_sel));
            return false;
        }
        if !cache.is_present() {
            self.raise_fault(databus, CpuFault::np(err_sel));
            return false;
        }
        Self::mark_descriptor_accessed(databus, &mut desc);
        self.seg_regs[seg_id] = selector;
        self.seg_cache[seg_id] = desc.to_cache();
        true
    }

    pub(super) fn far_jmp(&mut self, databus: &mut DataBus, new_cs: u16, new_ip: u16) {
        if self.faulted {
            return;
        }
        if !self.is_protected_mode() {
            self.seg_regs[REG_CS] = new_cs;
            self.seg_cache[REG_CS] = SegmentCache::real_mode(new_cs);
            self.ip = new_ip;
            self.flush_prefetch();
            return;
        }

        let err_sel = new_cs & 0xFFFC;
        if err_sel == 0 {
            self.raise_fault(databus, CpuFault::gp(0));
            return;
        }
        let mut desc = match self.read_descriptor(databus, new_cs) {
            Ok(d) => d,
            Err(f) => {
                self.raise_fault(databus, f);
                return;
            }
        };

        if !desc.is_system() {
            let cache = desc.to_cache();
            if !cache.is_code() {
                self.raise_fault(databus, CpuFault::gp(err_sel));
                return;
            }
            let rpl = (new_cs & 3) as u8;
            if cache.is_conforming() {
                if cache.dpl() > self.cpl {
                    self.raise_fault(databus, CpuFault::gp(err_sel));
                    return;
                }
            } else if rpl > self.cpl || cache.dpl() != self.cpl {
                self.raise_fault(databus, CpuFault::gp(err_sel));
                return;
            }
            if !cache.is_present() {
                self.raise_fault(databus, CpuFault::np(err_sel));
                return;
            }
            if new_ip > cache.limit {
                self.raise_fault(databus, CpuFault::gp(0));
                return;
            }
            Self::mark_descriptor_accessed(databus, &mut desc);
            self.seg_regs[REG_CS] = (new_cs & !3) | (self.cpl as u16);
            self.seg_cache[REG_CS] = desc.to_cache();
            self.ip = new_ip;
            self.flush_prefetch();
            return;
        }

        // System descriptor: Call Gate, Available TSS, or Task Gate
        let rpl = (new_cs & 3) as u8;
        if self.cpl.max(rpl) > desc.dpl() {
            self.raise_fault(databus, CpuFault::gp(err_sel));
            return;
        }
        match desc.sys_type() {
            SYS_TYPE_CALL_GATE => {
                if !desc.is_present() {
                    self.raise_fault(databus, CpuFault::np(err_sel));
                    return;
                }
                let target_sel = desc.gate_selector();
                let target_off = desc.gate_offset();
                let t_err = target_sel & 0xFFFC;
                if t_err == 0 {
                    self.raise_fault(databus, CpuFault::gp(0));
                    return;
                }
                let mut t_desc = match self.read_descriptor(databus, target_sel) {
                    Ok(d) => d,
                    Err(f) => {
                        self.raise_fault(databus, f);
                        return;
                    }
                };
                let t_cache = t_desc.to_cache();
                if !t_cache.is_code() {
                    self.raise_fault(databus, CpuFault::gp(t_err));
                    return;
                }
                // JMP through Call Gate cannot change privilege level.
                if t_cache.is_conforming() {
                    if t_cache.dpl() > self.cpl {
                        self.raise_fault(databus, CpuFault::gp(t_err));
                        return;
                    }
                } else if t_cache.dpl() != self.cpl {
                    self.raise_fault(databus, CpuFault::gp(t_err));
                    return;
                }
                if !t_cache.is_present() {
                    self.raise_fault(databus, CpuFault::np(t_err));
                    return;
                }
                if target_off > t_cache.limit {
                    self.raise_fault(databus, CpuFault::gp(0));
                    return;
                }
                Self::mark_descriptor_accessed(databus, &mut t_desc);
                self.seg_regs[REG_CS] = (target_sel & !3) | (self.cpl as u16);
                self.seg_cache[REG_CS] = t_desc.to_cache();
                self.ip = target_off;
                self.flush_prefetch();
            }
            SYS_TYPE_TSS_AVAIL => {
                if (new_cs & 0x0004) != 0 {
                    self.raise_fault(databus, CpuFault::gp(err_sel));
                    return;
                }
                if !desc.is_present() {
                    self.raise_fault(databus, CpuFault::np(err_sel));
                    return;
                }
                if let Err(err) = self.task_switch(databus, new_cs, TaskSwitchKind::Jmp) {
                    self.raise_task_switch_fault(databus, err);
                }
            }
            SYS_TYPE_TASK_GATE => {
                if !desc.is_present() {
                    self.raise_fault(databus, CpuFault::np(err_sel));
                    return;
                }
                let tss_sel = desc.gate_selector();
                if let Err(err) = self.task_switch(databus, tss_sel, TaskSwitchKind::Jmp) {
                    self.raise_task_switch_fault(databus, err);
                }
            }
            _ => {
                self.raise_fault(databus, CpuFault::gp(err_sel));
            }
        }
    }

    pub(super) fn far_call(&mut self, databus: &mut DataBus, new_cs: u16, new_ip: u16) {
        if self.faulted {
            return;
        }
        if !self.is_protected_mode() {
            let old_cs = self.seg_regs[REG_CS];
            let old_ip = self.ip;
            self.push(databus, old_cs);
            self.push(databus, old_ip);
            if self.faulted {
                return;
            }
            self.seg_regs[REG_CS] = new_cs;
            self.seg_cache[REG_CS] = SegmentCache::real_mode(new_cs);
            self.ip = new_ip;
            self.flush_prefetch();
            return;
        }

        let err_sel = new_cs & 0xFFFC;
        if err_sel == 0 {
            self.raise_fault(databus, CpuFault::gp(0));
            return;
        }
        let mut desc = match self.read_descriptor(databus, new_cs) {
            Ok(d) => d,
            Err(f) => {
                self.raise_fault(databus, f);
                return;
            }
        };

        if !desc.is_system() {
            let cache = desc.to_cache();
            if !cache.is_code() {
                self.raise_fault(databus, CpuFault::gp(err_sel));
                return;
            }
            let rpl = (new_cs & 3) as u8;
            if cache.is_conforming() {
                if cache.dpl() > self.cpl {
                    self.raise_fault(databus, CpuFault::gp(err_sel));
                    return;
                }
            } else if rpl > self.cpl || cache.dpl() != self.cpl {
                self.raise_fault(databus, CpuFault::gp(err_sel));
                return;
            }
            if !cache.is_present() {
                self.raise_fault(databus, CpuFault::np(err_sel));
                return;
            }
            if new_ip > cache.limit {
                self.raise_fault(databus, CpuFault::gp(0));
                return;
            }
            let old_cs = self.seg_regs[REG_CS];
            let old_ip = self.ip;
            self.push(databus, old_cs);
            self.push(databus, old_ip);
            if self.faulted {
                return;
            }
            Self::mark_descriptor_accessed(databus, &mut desc);
            self.seg_regs[REG_CS] = (new_cs & !3) | (self.cpl as u16);
            self.seg_cache[REG_CS] = desc.to_cache();
            self.ip = new_ip;
            self.flush_prefetch();
            return;
        }

        // System descriptor
        let rpl = (new_cs & 3) as u8;
        if self.cpl.max(rpl) > desc.dpl() {
            self.raise_fault(databus, CpuFault::gp(err_sel));
            return;
        }
        match desc.sys_type() {
            SYS_TYPE_CALL_GATE => {
                if !desc.is_present() {
                    self.raise_fault(databus, CpuFault::np(err_sel));
                    return;
                }
                let target_sel = desc.gate_selector();
                let target_off = desc.gate_offset();
                let word_count = desc.gate_word_count();
                let t_err = target_sel & 0xFFFC;
                if t_err == 0 {
                    self.raise_fault(databus, CpuFault::gp(0));
                    return;
                }
                let mut t_desc = match self.read_descriptor(databus, target_sel) {
                    Ok(d) => d,
                    Err(f) => {
                        self.raise_fault(databus, f);
                        return;
                    }
                };
                let t_cache = t_desc.to_cache();
                if !t_cache.is_code() || t_cache.dpl() > self.cpl {
                    self.raise_fault(databus, CpuFault::gp(t_err));
                    return;
                }
                if !t_cache.is_present() {
                    self.raise_fault(databus, CpuFault::np(t_err));
                    return;
                }
                if target_off > t_cache.limit {
                    self.raise_fault(databus, CpuFault::gp(0));
                    return;
                }

                if !t_cache.is_conforming() && t_cache.dpl() < self.cpl {
                    // Inner-level call: switch stack via TSS and copy `word_count` parameter words.
                    let new_cpl = t_cache.dpl();
                    let (mut new_sp, new_ss) = match self.read_tss_ring_stack(databus, new_cpl) {
                        Ok(pair) => pair,
                        Err(f) => {
                            self.raise_fault(databus, f);
                            return;
                        }
                    };
                    let mut new_ss_desc = match self.validate_inner_ss(databus, new_ss, new_cpl) {
                        Ok(d) => d,
                        Err(f) => {
                            self.raise_fault(databus, f);
                            return;
                        }
                    };
                    let new_ss_cache = new_ss_desc.to_cache();

                    // Read parameters from caller's stack before modifying new stack.
                    let mut params = [0u16; 31];
                    let old_ss = self.seg_regs[REG_SS];
                    let old_sp = self.regs[REG_SP];
                    for (i, slot) in params.iter_mut().enumerate().take(word_count as usize) {
                        let off = old_sp.wrapping_add((i as u16) * 2);
                        *slot = self.mem_read16(databus, REG_SS, off);
                        if self.faulted {
                            return;
                        }
                    }

                    // Push old SS, old SP, parameters (in reverse order), old CS, old IP onto inner stack.
                    let push_result = (|| -> Result<(), CpuFault> {
                        Self::push_to_stack(databus, new_ss_cache, &mut new_sp, old_ss, 0)?;
                        Self::push_to_stack(databus, new_ss_cache, &mut new_sp, old_sp, 0)?;
                        for i in (0..(word_count as usize)).rev() {
                            Self::push_to_stack(databus, new_ss_cache, &mut new_sp, params[i], 0)?;
                        }
                        Self::push_to_stack(
                            databus,
                            new_ss_cache,
                            &mut new_sp,
                            self.seg_regs[REG_CS],
                            0,
                        )?;
                        Self::push_to_stack(databus, new_ss_cache, &mut new_sp, self.ip, 0)?;
                        Ok(())
                    })();
                    if let Err(f) = push_result {
                        self.raise_fault(databus, f);
                        return;
                    }

                    Self::mark_descriptor_accessed(databus, &mut new_ss_desc);
                    Self::mark_descriptor_accessed(databus, &mut t_desc);
                    self.cpl = new_cpl;
                    self.seg_regs[REG_SS] = new_ss;
                    self.seg_cache[REG_SS] = new_ss_desc.to_cache();
                    self.regs[REG_SP] = new_sp;
                    self.seg_regs[REG_CS] = (target_sel & !3) | (new_cpl as u16);
                    self.seg_cache[REG_CS] = t_desc.to_cache();
                    self.ip = target_off;
                    self.flush_prefetch();
                } else {
                    // Same-level Call Gate
                    let old_cs = self.seg_regs[REG_CS];
                    let old_ip = self.ip;
                    self.push(databus, old_cs);
                    self.push(databus, old_ip);
                    if self.faulted {
                        return;
                    }
                    Self::mark_descriptor_accessed(databus, &mut t_desc);
                    self.seg_regs[REG_CS] = (target_sel & !3) | (self.cpl as u16);
                    self.seg_cache[REG_CS] = t_desc.to_cache();
                    self.ip = target_off;
                    self.flush_prefetch();
                }
            }
            SYS_TYPE_TSS_AVAIL => {
                if (new_cs & 0x0004) != 0 {
                    self.raise_fault(databus, CpuFault::gp(err_sel));
                    return;
                }
                if !desc.is_present() {
                    self.raise_fault(databus, CpuFault::np(err_sel));
                    return;
                }
                if let Err(err) = self.task_switch(databus, new_cs, TaskSwitchKind::Call) {
                    self.raise_task_switch_fault(databus, err);
                }
            }
            SYS_TYPE_TASK_GATE => {
                if !desc.is_present() {
                    self.raise_fault(databus, CpuFault::np(err_sel));
                    return;
                }
                let tss_sel = desc.gate_selector();
                if let Err(err) = self.task_switch(databus, tss_sel, TaskSwitchKind::Call) {
                    self.raise_task_switch_fault(databus, err);
                }
            }
            _ => {
                self.raise_fault(databus, CpuFault::gp(err_sel));
            }
        }
    }

    pub(super) fn far_ret(&mut self, databus: &mut DataBus, pop_bytes: u16) {
        if self.faulted {
            return;
        }
        if !self.is_protected_mode() {
            let new_ip = self.pop(databus);
            let new_cs = self.pop(databus);
            if self.faulted {
                return;
            }
            self.regs[REG_SP] = self.regs[REG_SP].wrapping_add(pop_bytes);
            self.seg_regs[REG_CS] = new_cs;
            self.seg_cache[REG_CS] = SegmentCache::real_mode(new_cs);
            self.ip = new_ip;
            self.flush_prefetch();
            return;
        }

        let new_ip = self.pop(databus);
        let new_cs = self.pop(databus);
        if self.faulted {
            return;
        }
        let new_rpl = (new_cs & 3) as u8;
        let err_sel = new_cs & 0xFFFC;
        if new_rpl < self.cpl || err_sel == 0 {
            self.raise_fault(databus, CpuFault::gp(err_sel));
            return;
        }
        let mut cs_desc = match self.read_descriptor(databus, new_cs) {
            Ok(d) => d,
            Err(f) => {
                self.raise_fault(databus, f);
                return;
            }
        };
        let cs_cache = cs_desc.to_cache();
        if !cs_cache.is_code() {
            self.raise_fault(databus, CpuFault::gp(err_sel));
            return;
        }
        if cs_cache.is_conforming() {
            if cs_cache.dpl() > new_rpl {
                self.raise_fault(databus, CpuFault::gp(err_sel));
                return;
            }
        } else if cs_cache.dpl() != new_rpl {
            self.raise_fault(databus, CpuFault::gp(err_sel));
            return;
        }
        if !cs_cache.is_present() {
            self.raise_fault(databus, CpuFault::np(err_sel));
            return;
        }
        if new_ip > cs_cache.limit {
            self.raise_fault(databus, CpuFault::gp(0));
            return;
        }

        if new_rpl == self.cpl {
            self.regs[REG_SP] = self.regs[REG_SP].wrapping_add(pop_bytes);
            Self::mark_descriptor_accessed(databus, &mut cs_desc);
            self.seg_regs[REG_CS] = new_cs;
            self.seg_cache[REG_CS] = cs_desc.to_cache();
            self.ip = new_ip;
            self.flush_prefetch();
        } else {
            // Outer-level return: pop outer SP and outer SS after skipping inner params.
            self.regs[REG_SP] = self.regs[REG_SP].wrapping_add(pop_bytes);
            let outer_sp = self.pop(databus);
            let outer_ss = self.pop(databus);
            if self.faulted {
                return;
            }
            let ss_err = outer_ss & 0xFFFC;
            if ss_err == 0 || (outer_ss & 3) as u8 != new_rpl {
                self.raise_fault(databus, CpuFault::gp(ss_err));
                return;
            }
            let mut ss_desc = match self.read_descriptor(databus, outer_ss) {
                Ok(d) => d,
                Err(f) => {
                    self.raise_fault(databus, f);
                    return;
                }
            };
            let ss_cache = ss_desc.to_cache();
            if !ss_cache.is_writable() || ss_cache.dpl() != new_rpl {
                self.raise_fault(databus, CpuFault::gp(ss_err));
                return;
            }
            if !ss_cache.is_present() {
                self.raise_fault(databus, CpuFault::ss(ss_err));
                return;
            }

            Self::mark_descriptor_accessed(databus, &mut cs_desc);
            Self::mark_descriptor_accessed(databus, &mut ss_desc);
            self.cpl = new_rpl;
            self.seg_regs[REG_CS] = new_cs;
            self.seg_cache[REG_CS] = cs_desc.to_cache();
            self.ip = new_ip;
            self.seg_regs[REG_SS] = outer_ss;
            self.seg_cache[REG_SS] = ss_desc.to_cache();
            self.regs[REG_SP] = outer_sp.wrapping_add(pop_bytes);
            self.validate_data_segs_after_priv_drop();
            self.flush_prefetch();
        }
    }

    pub(super) fn iret_op(&mut self, databus: &mut DataBus) {
        if self.faulted {
            return;
        }
        if !self.is_protected_mode() {
            let new_ip = self.pop(databus);
            let new_cs = self.pop(databus);
            let flags = self.pop(databus);
            if self.faulted {
                return;
            }
            self.ip = new_ip;
            self.seg_regs[REG_CS] = new_cs;
            self.seg_cache[REG_CS] = SegmentCache::real_mode(new_cs);
            self.parse_flags_word(flags);
            self.flush_prefetch();
            return;
        }

        // Protected Mode Nested Task return (NT = 1)
        if self.nt != 0 {
            if !self.tr_cache.valid || !self.tr_cache.is_present() || self.tr_cache.limit < 1 {
                self.raise_fault(databus, CpuFault::ts(self.tr & 0xFFFC));
                return;
            }
            let back_link = Self::read_phys_u16(databus, self.tr_cache.base);
            if let Err(err) = self.task_switch(databus, back_link, TaskSwitchKind::Iret) {
                self.raise_task_switch_fault(databus, err);
            }
            return;
        }

        let new_ip = self.pop(databus);
        let new_cs = self.pop(databus);
        let new_flags = self.pop(databus);
        if self.faulted {
            return;
        }
        let old_cpl = self.cpl;
        let old_iopl = self.iopl;
        let new_rpl = (new_cs & 3) as u8;
        let err_sel = new_cs & 0xFFFC;
        if new_rpl < old_cpl || err_sel == 0 {
            self.raise_fault(databus, CpuFault::gp(err_sel));
            return;
        }
        let mut cs_desc = match self.read_descriptor(databus, new_cs) {
            Ok(d) => d,
            Err(f) => {
                self.raise_fault(databus, f);
                return;
            }
        };
        let cs_cache = cs_desc.to_cache();
        if !cs_cache.is_code() {
            self.raise_fault(databus, CpuFault::gp(err_sel));
            return;
        }
        if cs_cache.is_conforming() {
            if cs_cache.dpl() > new_rpl {
                self.raise_fault(databus, CpuFault::gp(err_sel));
                return;
            }
        } else if cs_cache.dpl() != new_rpl {
            self.raise_fault(databus, CpuFault::gp(err_sel));
            return;
        }
        if !cs_cache.is_present() {
            self.raise_fault(databus, CpuFault::np(err_sel));
            return;
        }
        if new_ip > cs_cache.limit {
            self.raise_fault(databus, CpuFault::gp(0));
            return;
        }

        if new_rpl == old_cpl {
            Self::mark_descriptor_accessed(databus, &mut cs_desc);
            self.seg_regs[REG_CS] = new_cs;
            self.seg_cache[REG_CS] = cs_desc.to_cache();
            self.ip = new_ip;
            self.parse_flags_word_pm(new_flags, old_cpl, old_iopl);
            self.flush_prefetch();
        } else {
            let outer_sp = self.pop(databus);
            let outer_ss = self.pop(databus);
            if self.faulted {
                return;
            }
            let ss_err = outer_ss & 0xFFFC;
            if ss_err == 0 || (outer_ss & 3) as u8 != new_rpl {
                self.raise_fault(databus, CpuFault::gp(ss_err));
                return;
            }
            let mut ss_desc = match self.read_descriptor(databus, outer_ss) {
                Ok(d) => d,
                Err(f) => {
                    self.raise_fault(databus, f);
                    return;
                }
            };
            let ss_cache = ss_desc.to_cache();
            if !ss_cache.is_writable() || ss_cache.dpl() != new_rpl {
                self.raise_fault(databus, CpuFault::gp(ss_err));
                return;
            }
            if !ss_cache.is_present() {
                self.raise_fault(databus, CpuFault::ss(ss_err));
                return;
            }
            Self::mark_descriptor_accessed(databus, &mut cs_desc);
            Self::mark_descriptor_accessed(databus, &mut ss_desc);
            self.cpl = new_rpl;
            self.seg_regs[REG_CS] = new_cs;
            self.seg_cache[REG_CS] = cs_desc.to_cache();
            self.ip = new_ip;
            self.seg_regs[REG_SS] = outer_ss;
            self.seg_cache[REG_SS] = ss_desc.to_cache();
            self.regs[REG_SP] = outer_sp;
            self.parse_flags_word_pm(new_flags, old_cpl, old_iopl);
            self.validate_data_segs_after_priv_drop();
            self.flush_prefetch();
        }
    }

    /// Delivers a software interrupt (`INT imm8`, `INT 3`, `INTO`).
    pub(super) fn deliver_software_int(&mut self, databus: &mut DataBus, vector: u8) {
        if self.faulted {
            return;
        }
        databus.record_software_int(
            vector,
            self.regs[REG_AX],
            self.seg_regs[REG_CS],
            self.first_ip,
        );
        if self.cpu_model == CpuModel::V30 {
            self.int_call(databus, vector);
            return;
        }
        self.add_cycles_type(TimingType::Exception);
        if let Err(err) = self.deliver_vector(databus, vector, None, true, false) {
            // Software INT failed (e.g. DPL check `#GP`/`#NP` at `first_ip`,
            // or post-switch fault inside a Task Gate target task).
            self.raise_task_switch_fault(databus, err);
        }
    }

    pub(super) fn task_switch(
        &mut self,
        databus: &mut DataBus,
        new_tr: u16,
        kind: TaskSwitchKind,
    ) -> Result<(), TaskSwitchError> {
        let pre_err = TaskSwitchError::pre;
        let post_err = TaskSwitchError::post;

        let err_sel = new_tr & 0xFFFC;
        if err_sel == 0 || (new_tr & 0x0004) != 0 {
            return Err(pre_err(CpuFault::ts(err_sel)));
        }
        let new_desc = self
            .read_descriptor(databus, new_tr)
            .map_err(|_| pre_err(CpuFault::ts(err_sel)))?;
        let expected_type = match kind {
            TaskSwitchKind::Iret => SYS_TYPE_TSS_BUSY,
            _ => SYS_TYPE_TSS_AVAIL,
        };
        if !new_desc.is_system() || new_desc.sys_type() != expected_type {
            return Err(pre_err(CpuFault::ts(err_sel)));
        }
        if !new_desc.is_present() {
            return Err(pre_err(CpuFault::np(err_sel)));
        }
        if new_desc.limit < 0x2B {
            return Err(pre_err(CpuFault::ts(err_sel)));
        }

        // Save outgoing task state into current TSS (if valid)
        if self.tr_cache.valid && self.tr_cache.limit >= 0x2B {
            let old_base = self.tr_cache.base;
            let mut flags_out = self.build_flags_word();
            if kind == TaskSwitchKind::Iret {
                flags_out &= !0x4000; // Clear NT in outgoing TSS on IRET
            }
            Self::write_phys_u16(databus, old_base.wrapping_add(0x0E), self.ip);
            Self::write_phys_u16(databus, old_base.wrapping_add(0x10), flags_out);
            Self::write_phys_u16(databus, old_base.wrapping_add(0x12), self.regs[REG_AX]);
            Self::write_phys_u16(databus, old_base.wrapping_add(0x14), self.regs[REG_CX]);
            Self::write_phys_u16(databus, old_base.wrapping_add(0x16), self.regs[REG_DX]);
            Self::write_phys_u16(databus, old_base.wrapping_add(0x18), self.regs[REG_BX]);
            Self::write_phys_u16(databus, old_base.wrapping_add(0x1A), self.regs[REG_SP]);
            Self::write_phys_u16(databus, old_base.wrapping_add(0x1C), self.regs[REG_BP]);
            Self::write_phys_u16(databus, old_base.wrapping_add(0x1E), self.regs[REG_SI]);
            Self::write_phys_u16(databus, old_base.wrapping_add(0x20), self.regs[REG_DI]);
            Self::write_phys_u16(databus, old_base.wrapping_add(0x22), self.seg_regs[REG_ES]);
            Self::write_phys_u16(databus, old_base.wrapping_add(0x24), self.seg_regs[REG_CS]);
            Self::write_phys_u16(databus, old_base.wrapping_add(0x26), self.seg_regs[REG_SS]);
            Self::write_phys_u16(databus, old_base.wrapping_add(0x28), self.seg_regs[REG_DS]);

            // Clear Busy bit on old TSS for JMP or IRET
            if matches!(kind, TaskSwitchKind::Jmp | TaskSwitchKind::Iret) {
                if let Ok(old_desc) = self.read_descriptor(databus, self.tr) {
                    let cleared = old_desc.access & !0x02;
                    databus.write8(old_desc.phys_addr.wrapping_add(5) & 0xFF_FFFF, cleared);
                }
            }
        }

        // Write Back Link on CALL / INT
        let new_base = new_desc.base & 0xFF_FFFF;
        if matches!(kind, TaskSwitchKind::Call | TaskSwitchKind::Int(_)) {
            Self::write_phys_u16(databus, new_base, self.tr);
        }

        // Mark new TSS busy in GDT
        let busy_access = new_desc.access | 0x02;
        databus.write8(new_desc.phys_addr.wrapping_add(5) & 0xFF_FFFF, busy_access);

        self.tr = new_tr;
        self.tr_cache = SegmentCache {
            base: new_base,
            limit: new_desc.limit,
            access: busy_access,
            valid: true,
        };
        self.msw |= MSW_TS; // Task Switched

        // Load incoming task registers from new TSS
        let new_ip = Self::read_phys_u16(databus, new_base.wrapping_add(0x0E));
        self.ip = new_ip;
        let mut new_flags = Self::read_phys_u16(databus, new_base.wrapping_add(0x10));
        if matches!(kind, TaskSwitchKind::Call | TaskSwitchKind::Int(_)) {
            new_flags |= 0x4000; // Set NT
        }
        self.regs[REG_AX] = Self::read_phys_u16(databus, new_base.wrapping_add(0x12));
        self.regs[REG_CX] = Self::read_phys_u16(databus, new_base.wrapping_add(0x14));
        self.regs[REG_DX] = Self::read_phys_u16(databus, new_base.wrapping_add(0x16));
        self.regs[REG_BX] = Self::read_phys_u16(databus, new_base.wrapping_add(0x18));
        self.regs[REG_SP] = Self::read_phys_u16(databus, new_base.wrapping_add(0x1A));
        self.regs[REG_BP] = Self::read_phys_u16(databus, new_base.wrapping_add(0x1C));
        self.regs[REG_SI] = Self::read_phys_u16(databus, new_base.wrapping_add(0x1E));
        self.regs[REG_DI] = Self::read_phys_u16(databus, new_base.wrapping_add(0x20));

        let new_es = Self::read_phys_u16(databus, new_base.wrapping_add(0x22));
        let new_cs = Self::read_phys_u16(databus, new_base.wrapping_add(0x24));
        let new_ss = Self::read_phys_u16(databus, new_base.wrapping_add(0x26));
        let new_ds = Self::read_phys_u16(databus, new_base.wrapping_add(0x28));
        let new_ldt = Self::read_phys_u16(databus, new_base.wrapping_add(0x2A));

        // Load LDT first so segment selectors may reference it
        if (new_ldt & 0xFFFC) == 0 {
            self.ldtr = 0;
            self.ldtr_cache = SegmentCache::invalid();
        } else {
            if (new_ldt & 0x0004) != 0 {
                return Err(post_err(CpuFault::ts(new_ldt & 0xFFFC)));
            }
            let ldt_desc = self
                .read_descriptor(databus, new_ldt)
                .map_err(|_| post_err(CpuFault::ts(new_ldt & 0xFFFC)))?;
            if !ldt_desc.is_system() || ldt_desc.sys_type() != SYS_TYPE_LDT {
                return Err(post_err(CpuFault::ts(new_ldt & 0xFFFC)));
            }
            if !ldt_desc.is_present() {
                return Err(post_err(CpuFault::ts(new_ldt & 0xFFFC)));
            }
            self.ldtr = new_ldt;
            self.ldtr_cache = ldt_desc.to_cache();
        }

        self.parse_flags_word_pm(new_flags, 0, 3);

        if (new_cs & 0xFFFC) == 0 {
            return Err(post_err(CpuFault::ts(0)));
        }
        let mut cs_desc = self
            .read_descriptor(databus, new_cs)
            .map_err(|_| post_err(CpuFault::ts(new_cs & 0xFFFC)))?;
        let cs_cache = cs_desc.to_cache();
        let new_cpl = (new_cs & 3) as u8;
        if !cs_cache.is_code() {
            return Err(post_err(CpuFault::ts(new_cs & 0xFFFC)));
        }
        if cs_cache.is_conforming() {
            if cs_cache.dpl() > new_cpl {
                return Err(post_err(CpuFault::ts(new_cs & 0xFFFC)));
            }
        } else if cs_cache.dpl() != new_cpl {
            return Err(post_err(CpuFault::ts(new_cs & 0xFFFC)));
        }
        if !cs_cache.is_present() {
            return Err(post_err(CpuFault::np(new_cs & 0xFFFC)));
        }
        if new_ip > cs_cache.limit {
            return Err(post_err(CpuFault::gp(0)));
        }
        Self::mark_descriptor_accessed(databus, &mut cs_desc);
        self.cpl = new_cpl;
        self.seg_regs[REG_CS] = new_cs;
        self.seg_cache[REG_CS] = cs_desc.to_cache();

        let mut ss_desc = self
            .validate_inner_ss(databus, new_ss, new_cpl)
            .map_err(post_err)?;
        Self::mark_descriptor_accessed(databus, &mut ss_desc);
        self.seg_regs[REG_SS] = new_ss;
        self.seg_cache[REG_SS] = ss_desc.to_cache();

        for &(seg_id, sel) in &[(REG_DS, new_ds), (REG_ES, new_es)] {
            if (sel & 0xFFFC) == 0 {
                self.seg_regs[seg_id] = sel;
                self.seg_cache[seg_id] = SegmentCache::invalid();
            } else {
                let mut d = self
                    .read_descriptor(databus, sel)
                    .map_err(|_| post_err(CpuFault::ts(sel & 0xFFFC)))?;
                let c = d.to_cache();
                let rpl = (sel & 3) as u8;
                if c.is_system()
                    || !c.is_readable()
                    || (!c.is_conforming() && new_cpl.max(rpl) > c.dpl())
                {
                    return Err(post_err(CpuFault::ts(sel & 0xFFFC)));
                }
                if !c.is_present() {
                    return Err(post_err(CpuFault::np(sel & 0xFFFC)));
                }
                Self::mark_descriptor_accessed(databus, &mut d);
                self.seg_regs[seg_id] = sel;
                self.seg_cache[seg_id] = d.to_cache();
            }
        }

        // If task switch was caused by an exception with an error code, push it on the new stack.
        if let TaskSwitchKind::Int(Some(ec)) = kind {
            let mut sp = self.regs[REG_SP];
            Self::push_to_stack(databus, self.seg_cache[REG_SS], &mut sp, ec, 0)
                .map_err(post_err)?;
            self.regs[REG_SP] = sp;
        }

        self.flush_prefetch();
        self.add_cycles(167);
        Ok(())
    }

    /// Executes Intel 80286 `LOADALL` (`0F 05`), loading full architectural state
    /// including hidden 24-bit descriptor caches from physical memory `0x000800..=0x000865`.
    pub(super) fn exec_loadall_286(&mut self, databus: &mut DataBus) {
        if !self.check_cpl0(databus) {
            return;
        }

        let read_cache = |bus: &mut DataBus, addr: u32| -> SegmentCache {
            let b0 = bus.read8(addr) as u32;
            let b1 = bus.read8(addr + 1) as u32;
            let b2 = bus.read8(addr + 2) as u32;
            let access = bus.read8(addr + 3);
            let limit = Self::read_phys_u16(bus, addr + 4);
            SegmentCache {
                base: b0 | (b1 << 8) | (b2 << 16),
                limit,
                access,
                valid: (access & 0x80) != 0,
            }
        };

        let read_dtr = |bus: &mut DataBus, addr: u32| -> DescriptorTableReg {
            let b0 = bus.read8(addr) as u32;
            let b1 = bus.read8(addr + 1) as u32;
            let b2 = bus.read8(addr + 2) as u32;
            let limit = Self::read_phys_u16(bus, addr + 4);
            DescriptorTableReg {
                base: b0 | (b1 << 8) | (b2 << 16),
                limit,
            }
        };

        // LOADALL can set or clear PE in MSW.
        let msw_raw = Self::read_phys_u16(databus, 0x0806);
        self.msw = MSW_UPPER_ONES | (msw_raw & 0x000F);

        self.tr = Self::read_phys_u16(databus, 0x0816);
        let flags = Self::read_phys_u16(databus, 0x0818);
        self.ip = Self::read_phys_u16(databus, 0x081A);
        self.ldtr = Self::read_phys_u16(databus, 0x081C);
        self.seg_regs[REG_DS] = Self::read_phys_u16(databus, 0x081E);
        self.seg_regs[REG_SS] = Self::read_phys_u16(databus, 0x0820);
        self.seg_regs[REG_CS] = Self::read_phys_u16(databus, 0x0822);
        self.seg_regs[REG_ES] = Self::read_phys_u16(databus, 0x0824);
        self.regs[REG_DI] = Self::read_phys_u16(databus, 0x0826);
        self.regs[REG_SI] = Self::read_phys_u16(databus, 0x0828);
        self.regs[REG_BP] = Self::read_phys_u16(databus, 0x082A);
        self.regs[REG_SP] = Self::read_phys_u16(databus, 0x082C);
        self.regs[REG_BX] = Self::read_phys_u16(databus, 0x082E);
        self.regs[REG_DX] = Self::read_phys_u16(databus, 0x0830);
        self.regs[REG_CX] = Self::read_phys_u16(databus, 0x0832);
        self.regs[REG_AX] = Self::read_phys_u16(databus, 0x0834);

        self.seg_cache[REG_ES] = read_cache(databus, 0x0836);
        self.seg_cache[REG_CS] = read_cache(databus, 0x083C);
        self.seg_cache[REG_SS] = read_cache(databus, 0x0842);
        self.seg_cache[REG_DS] = read_cache(databus, 0x0848);
        self.gdtr = read_dtr(databus, 0x084E);
        self.ldtr_cache = read_cache(databus, 0x0854);
        self.idtr = read_dtr(databus, 0x085A);
        self.tr_cache = read_cache(databus, 0x0860);

        if self.is_protected_mode() {
            self.cpl = self.seg_cache[REG_SS].dpl();
            self.parse_flags_word_pm(flags, 0, 3);
        } else {
            self.cpl = 0;
            self.parse_flags_word(flags);
            // In Real Mode after LOADALL, descriptor caches remain valid with loaded 24-bit bases.
            for cache in &mut self.seg_cache {
                cache.valid = true;
            }
        }

        self.flush_prefetch();
        self.add_cycles(195);
    }

    #[inline]
    fn seg_fault(seg_id: usize) -> CpuFault {
        if seg_id == REG_SS {
            CpuFault::ss(0)
        } else {
            CpuFault::gp(0)
        }
    }

    #[inline]
    fn read_phys_u16(databus: &mut DataBus, phys: u32) -> u16 {
        let lo = databus.read8(phys & 0xFF_FFFF) as u16;
        let hi = databus.read8(phys.wrapping_add(1) & 0xFF_FFFF) as u16;
        lo | (hi << 8)
    }

    #[inline]
    fn write_phys_u16(databus: &mut DataBus, phys: u32, val: u16) {
        databus.write8(phys & 0xFF_FFFF, val as u8);
        databus.write8(phys.wrapping_add(1) & 0xFF_FFFF, (val >> 8) as u8);
    }

    #[inline]
    fn read_phys_bytes8(databus: &mut DataBus, phys: u32) -> [u8; 8] {
        let mut b = [0u8; 8];
        for (i, slot) in b.iter_mut().enumerate() {
            *slot = databus.read8(phys.wrapping_add(i as u32) & 0xFF_FFFF);
        }
        b
    }

    /// Nullifies `DS` / `ES` on outer-privilege returns if their cached DPL < new CPL.
    fn validate_data_segs_after_priv_drop(&mut self) {
        for &seg_id in &[REG_DS, REG_ES] {
            let c = self.seg_cache[seg_id];
            if c.valid && !c.is_conforming() && c.dpl() < self.cpl {
                self.seg_regs[seg_id] = 0;
                self.seg_cache[seg_id] = SegmentCache::invalid();
            }
        }
    }

    /// Reads `(SP, SS)` for target ring `dpl` (`0..=2`) from the current 286 TSS.
    fn read_tss_ring_stack(&self, databus: &mut DataBus, dpl: u8) -> Result<(u16, u16), CpuFault> {
        if !self.tr_cache.valid || !self.tr_cache.is_present() {
            return Err(CpuFault::ts(self.tr & 0xFFFC));
        }
        let off = 2u32 + (dpl as u32) * 4;
        if off + 3 > self.tr_cache.limit as u32 {
            return Err(CpuFault::ts(self.tr & 0xFFFC));
        }
        let phys = (self.tr_cache.base.wrapping_add(off)) & 0xFF_FFFF;
        let sp = Self::read_phys_u16(databus, phys);
        let ss = Self::read_phys_u16(databus, phys.wrapping_add(2));
        Ok((sp, ss))
    }

    /// Validates a new stack segment loaded from TSS during an inner-level call or interrupt.
    fn validate_inner_ss(
        &self,
        databus: &mut DataBus,
        ss_sel: u16,
        target_cpl: u8,
    ) -> Result<RawDescriptor, CpuFault> {
        let err_sel = ss_sel & 0xFFFC;
        if err_sel == 0 {
            return Err(CpuFault::ts(0));
        }
        let desc = self
            .read_descriptor(databus, ss_sel)
            .map_err(|_| CpuFault::ts(err_sel))?;
        let c = desc.to_cache();
        if (ss_sel & 3) as u8 != target_cpl || !c.is_writable() || c.dpl() != target_cpl {
            return Err(CpuFault::ts(err_sel));
        }
        if !c.is_present() {
            return Err(CpuFault::ss(err_sel));
        }
        Ok(desc)
    }

    /// Pushes a 16-bit word onto an explicit `(ss_cache, sp)` pair, returning `#SS(0)` on limit violation.
    fn push_to_stack(
        databus: &mut DataBus,
        ss_cache: SegmentCache,
        sp: &mut u16,
        val: u16,
        err_code: u16,
    ) -> Result<(), CpuFault> {
        let new_sp = sp.wrapping_sub(2);
        if !ss_cache.valid
            || !ss_cache.is_present()
            || !ss_cache.is_writable()
            || !ss_cache.check_limit(new_sp, 2)
        {
            return Err(CpuFault::ss(err_code));
        }
        *sp = new_sp;
        let phys = (ss_cache.base.wrapping_add(new_sp as u32)) & 0xFF_FFFF;
        Self::write_phys_u16(databus, phys, val);
        Ok(())
    }

    fn deliver_exception_chain(
        &mut self,
        databus: &mut DataBus,
        mut fault: CpuFault,
        external: bool,
    ) {
        self.add_cycles_type(TimingType::Exception);
        loop {
            match self.deliver_vector(databus, fault.vector, fault.error_code, false, external) {
                Ok(()) => {
                    self.exc_depth = 0;
                    return;
                }
                Err(err) => {
                    let second = err.fault;
                    if self.exc_depth == 0 {
                        if fault.is_contributory() && second.is_contributory() {
                            self.exc_depth = 1;
                            fault = CpuFault::with_code(EXC_DF, 0);
                        } else {
                            self.exc_depth = 1;
                            fault = second;
                        }
                    } else {
                        // 80286 Triple Fault -> Shutdown Cycle -> PC-98 hardware CPU Reset.
                        log::warn!(
                            "80286 Triple Fault (Shutdown) during vector {:02X}h at {:04X}:{:04X}; triggering CPU reset",
                            fault.vector,
                            self.seg_regs[REG_CS],
                            self.ip
                        );
                        self.exc_depth = 0;
                        databus.trigger_cpu_shutdown_reset();
                        self.reset();
                        return;
                    }
                }
            }
        }
    }

    fn deliver_vector(
        &mut self,
        databus: &mut DataBus,
        vector: u8,
        error_code: Option<u16>,
        is_software: bool,
        external: bool,
    ) -> Result<(), TaskSwitchError> {
        if !self.is_protected_mode() {
            // 80286 Real Mode: uses IDTR (default base=0, limit=0x03FF), no error code pushed.
            return (|| -> Result<(), CpuFault> {
                let idt_off = (vector as u32) * 4;
                if idt_off + 3 > self.idtr.limit as u32 {
                    return Err(CpuFault::gp(0));
                }
                let flags = self.build_flags_word();
                let old_cs = self.seg_regs[REG_CS];
                let old_ip = self.ip;
                let mut sp = self.regs[REG_SP];
                let ss_cache = self.seg_cache[REG_SS];
                Self::push_to_stack(databus, ss_cache, &mut sp, flags, 0)?;
                Self::push_to_stack(databus, ss_cache, &mut sp, old_cs, 0)?;
                Self::push_to_stack(databus, ss_cache, &mut sp, old_ip, 0)?;
                self.regs[REG_SP] = sp;

                let phys = (self.idtr.base.wrapping_add(idt_off)) & 0xFF_FFFF;
                let new_ip = Self::read_phys_u16(databus, phys);
                let new_cs = Self::read_phys_u16(databus, phys.wrapping_add(2));
                self.seg_regs[REG_CS] = new_cs;
                self.seg_cache[REG_CS] = SegmentCache::real_mode(new_cs);
                self.ip = new_ip;
                self.ifl = 0;
                self.tf = 0;
                self.flush_prefetch();
                Ok(())
            })()
            .map_err(TaskSwitchError::pre);
        }

        // Protected Mode IDT gate lookup
        let ext_bit: u16 = u16::from(external || !is_software);
        let idt_err = ((vector as u16) << 3) | 2 | ext_bit;
        let idt_off = (vector as u32) * 8;
        if idt_off + 7 > self.idtr.limit as u32 {
            return Err(TaskSwitchError::pre(CpuFault::gp(idt_err)));
        }

        let phys = (self.idtr.base.wrapping_add(idt_off)) & 0xFF_FFFF;
        let gate = RawDescriptor::from_bytes(Self::read_phys_bytes8(databus, phys), phys);
        if !gate.is_system() {
            return Err(TaskSwitchError::pre(CpuFault::gp(idt_err)));
        }
        let gtype = gate.sys_type();
        if !matches!(
            gtype,
            SYS_TYPE_TASK_GATE | SYS_TYPE_INT_GATE | SYS_TYPE_TRAP_GATE
        ) {
            return Err(TaskSwitchError::pre(CpuFault::gp(idt_err)));
        }
        if is_software && self.cpl > gate.dpl() {
            return Err(TaskSwitchError::pre(CpuFault::gp(
                ((vector as u16) << 3) | 2,
            )));
        }
        if !gate.is_present() {
            return Err(TaskSwitchError::pre(CpuFault::np(idt_err)));
        }

        if gtype == SYS_TYPE_TASK_GATE {
            let tss_sel = gate.gate_selector();
            return self.task_switch(databus, tss_sel, TaskSwitchKind::Int(error_code));
        }

        // Interrupt Gate (0x06) or Trap Gate (0x07)
        (|| -> Result<(), CpuFault> {
            let target_sel = gate.gate_selector();
            let target_off = gate.gate_offset();
            let t_err = (target_sel & 0xFFFC) | ext_bit;
            if (target_sel & 0xFFFC) == 0 {
                return Err(CpuFault::gp(ext_bit));
            }
            let mut t_desc = self
                .read_descriptor(databus, target_sel)
                .map_err(|_| CpuFault::gp(t_err))?;
            let t_cache = t_desc.to_cache();
            if !t_cache.is_code() || t_cache.dpl() > self.cpl {
                return Err(CpuFault::gp(t_err));
            }
            if !t_cache.is_present() {
                return Err(CpuFault::np(t_err));
            }
            if target_off > t_cache.limit {
                return Err(CpuFault::gp(0));
            }

            let new_cpl = if t_cache.is_conforming() {
                self.cpl
            } else {
                t_cache.dpl()
            };
            let old_flags = self.build_flags_word();
            let old_cs = self.seg_regs[REG_CS];
            let old_ip = self.ip;

            if new_cpl < self.cpl {
                // Privilege transition: switch stack via TSS
                let (mut new_sp, new_ss) = self.read_tss_ring_stack(databus, new_cpl)?;
                let mut new_ss_desc = self.validate_inner_ss(databus, new_ss, new_cpl)?;
                let new_ss_cache = new_ss_desc.to_cache();

                Self::push_to_stack(databus, new_ss_cache, &mut new_sp, self.seg_regs[REG_SS], 0)?;
                Self::push_to_stack(databus, new_ss_cache, &mut new_sp, self.regs[REG_SP], 0)?;
                Self::push_to_stack(databus, new_ss_cache, &mut new_sp, old_flags, 0)?;
                Self::push_to_stack(databus, new_ss_cache, &mut new_sp, old_cs, 0)?;
                Self::push_to_stack(databus, new_ss_cache, &mut new_sp, old_ip, 0)?;
                if let Some(ec) = error_code {
                    Self::push_to_stack(databus, new_ss_cache, &mut new_sp, ec, 0)?;
                }

                Self::mark_descriptor_accessed(databus, &mut new_ss_desc);
                self.cpl = new_cpl;
                self.seg_regs[REG_SS] = new_ss;
                self.seg_cache[REG_SS] = new_ss_desc.to_cache();
                self.regs[REG_SP] = new_sp;
            } else {
                // Same privilege level
                let mut sp = self.regs[REG_SP];
                let ss_cache = self.seg_cache[REG_SS];
                Self::push_to_stack(databus, ss_cache, &mut sp, old_flags, 0)?;
                Self::push_to_stack(databus, ss_cache, &mut sp, old_cs, 0)?;
                Self::push_to_stack(databus, ss_cache, &mut sp, old_ip, 0)?;
                if let Some(ec) = error_code {
                    Self::push_to_stack(databus, ss_cache, &mut sp, ec, 0)?;
                }
                self.regs[REG_SP] = sp;
            }

            Self::mark_descriptor_accessed(databus, &mut t_desc);
            self.seg_regs[REG_CS] = (target_sel & !3) | (self.cpl as u16);
            self.seg_cache[REG_CS] = t_desc.to_cache();
            self.ip = target_off;
            if gtype == SYS_TYPE_INT_GATE {
                self.ifl = 0;
            }
            self.tf = 0;
            self.nt = 0;
            self.flush_prefetch();
            Ok(())
        })()
        .map_err(TaskSwitchError::pre)
    }

    /// Validates a segment selector in 80286 Protected Mode without raising guest faults.
    fn resolve_pm_segment_for_debugger(
        &self,
        databus: &mut DataBus,
        seg_id: usize,
        selector: u16,
    ) -> Result<SegmentCache, String> {
        let is_null = (selector & 0xFFFC) == 0;
        if seg_id == REG_CS {
            if is_null {
                return Err("Cannot set null selector to CS in 80286 Protected Mode".to_string());
            }
            let desc = self.read_descriptor(databus, selector).map_err(|f| {
                format!(
                    "Invalid CS selector 0x{selector:04X} in Protected Mode (fault vector 0x{:02X})",
                    f.vector
                )
            })?;
            let cache = desc.to_cache();
            if cache.is_system() || !cache.is_code() || !cache.is_present() {
                return Err(format!(
                    "CS selector 0x{selector:04X} is not a present code segment (access=0x{:02X})",
                    cache.access
                ));
            }
            return Ok(cache);
        }

        if seg_id == REG_SS {
            if is_null {
                return Err("Cannot set null selector to SS in 80286 Protected Mode".to_string());
            }
            let desc = self.read_descriptor(databus, selector).map_err(|f| {
                format!(
                    "Invalid SS selector 0x{selector:04X} in Protected Mode (fault vector 0x{:02X})",
                    f.vector
                )
            })?;
            let cache = desc.to_cache();
            if cache.is_system() || !cache.is_writable() || !cache.is_present() {
                return Err(format!(
                    "SS selector 0x{selector:04X} is not a present writable data segment (access=0x{:02X})",
                    cache.access
                ));
            }
            return Ok(cache);
        }

        // DS / ES allow null selector in Protected Mode.
        if is_null {
            return Ok(SegmentCache::invalid());
        }
        let desc = self.read_descriptor(databus, selector).map_err(|f| {
            format!(
                "Invalid data selector 0x{selector:04X} in Protected Mode (fault vector 0x{:02X})",
                f.vector
            )
        })?;
        let cache = desc.to_cache();
        if cache.is_system() || !cache.is_readable() || !cache.is_present() {
            return Err(format!(
                "Data selector 0x{selector:04X} is not a present readable segment (access=0x{:02X})",
                cache.access
            ));
        }
        Ok(cache)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TaskSwitchKind {
    Jmp,
    Call,
    Iret,
    Int(Option<u16>),
}

#[derive(Debug, Clone, Copy)]
pub(super) struct TaskSwitchError {
    pub fault: CpuFault,
    pub in_new_task: bool,
}

impl TaskSwitchError {
    #[inline]
    fn pre(fault: CpuFault) -> Self {
        Self {
            fault,
            in_new_task: false,
        }
    }

    #[inline]
    fn post(fault: CpuFault) -> Self {
        Self {
            fault,
            in_new_task: true,
        }
    }
}
