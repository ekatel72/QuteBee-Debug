// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust and modified from XTulator (`XTulator/cpu/cpu.c`, `cpu.h`).
// Original work: Copyright (C) 2020 Mike Chambers (GPL-2.0-or-later).
// NEC V30 (uPD70116) cycle timings referenced from MAME (`devices/cpu/nec/necinstr.hxx`).

use super::i286_types::{
    CpuModel, DescriptorTableReg, PrefetchQueue, RepResumeState, SegmentCache, CYCLES_286,
    MSW_UPPER_ONES,
};
use crate::machine::snapshot::{
    CpuSnapshot, DescriptorTableSnapshot, SegmentCacheSnapshot, CPU_MODEL_I286, CPU_MODEL_V30,
};

// --- Partial CPU register patch (C-ABI compatible for FFI & debugger) ---

pub const CPU_PATCH_AX: u32 = 1 << 0;
pub const CPU_PATCH_BX: u32 = 1 << 1;
pub const CPU_PATCH_CX: u32 = 1 << 2;
pub const CPU_PATCH_DX: u32 = 1 << 3;
pub const CPU_PATCH_SP: u32 = 1 << 4;
pub const CPU_PATCH_BP: u32 = 1 << 5;
pub const CPU_PATCH_SI: u32 = 1 << 6;
pub const CPU_PATCH_DI: u32 = 1 << 7;
pub const CPU_PATCH_ES: u32 = 1 << 8;
pub const CPU_PATCH_CS: u32 = 1 << 9;
pub const CPU_PATCH_SS: u32 = 1 << 10;
pub const CPU_PATCH_DS: u32 = 1 << 11;
pub const CPU_PATCH_IP: u32 = 1 << 12;
pub const CPU_PATCH_FLAGS: u32 = 1 << 13;

pub const REG_CS: usize = 1;
pub const REG_DS: usize = 3;

pub(crate) const REP_NONE: u8 = 0;
pub(crate) const REP_E: u8 = 1; // 0xF3 REP / REPE / REPZ
pub(crate) const REP_NE: u8 = 2; // 0xF2 REPNE / REPNZ
pub(crate) const REP_NC: u8 = 3; // 0x64 REPNC (NEC V30)
pub(crate) const REP_C: u8 = 4; // 0x65 REPC  (NEC V30)

pub(crate) const REG_AX: usize = 0;
pub(crate) const REG_CX: usize = 1;
pub(crate) const REG_DX: usize = 2;
pub(crate) const REG_BX: usize = 3;
pub(crate) const REG_SP: usize = 4;
pub(crate) const REG_BP: usize = 5;
pub(crate) const REG_SI: usize = 6;
pub(crate) const REG_DI: usize = 7;
pub(crate) const REG_ES: usize = 0;
pub(crate) const REG_SS: usize = 2;
pub(crate) const REG_AL: usize = 0;
pub(crate) const REG_AH: usize = 1;
pub(crate) const REG_CL: usize = 2;
pub(crate) const REG_CH: usize = 3;
pub(crate) const REG_DL: usize = 4;
pub(crate) const REG_DH: usize = 5;
pub(crate) const REG_BL: usize = 6;
pub(crate) const REG_BH: usize = 7;

/// Bitmask-driven partial update payload for architectural 16-bit CPU registers.
/// Only fields whose corresponding `CPU_PATCH_*` bit is set in `mask` are written.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuRegPatch {
    pub mask: u32,
    pub ax: u16,
    pub bx: u16,
    pub cx: u16,
    pub dx: u16,
    pub sp: u16,
    pub bp: u16,
    pub si: u16,
    pub di: u16,
    pub es: u16,
    pub cs: u16,
    pub ss: u16,
    pub ds: u16,
    pub ip: u16,
    pub flags: u16,
}

impl CpuRegPatch {
    pub const fn empty() -> Self {
        Self {
            mask: 0,
            ax: 0,
            bx: 0,
            cx: 0,
            dx: 0,
            sp: 0,
            bp: 0,
            si: 0,
            di: 0,
            es: 0,
            cs: 0,
            ss: 0,
            ds: 0,
            ip: 0,
            flags: 0,
        }
    }

    pub const fn with_ax(mut self, v: u16) -> Self {
        self.mask |= CPU_PATCH_AX;
        self.ax = v;
        self
    }
    pub const fn with_bx(mut self, v: u16) -> Self {
        self.mask |= CPU_PATCH_BX;
        self.bx = v;
        self
    }
    pub const fn with_cx(mut self, v: u16) -> Self {
        self.mask |= CPU_PATCH_CX;
        self.cx = v;
        self
    }
    pub const fn with_dx(mut self, v: u16) -> Self {
        self.mask |= CPU_PATCH_DX;
        self.dx = v;
        self
    }
    pub const fn with_sp(mut self, v: u16) -> Self {
        self.mask |= CPU_PATCH_SP;
        self.sp = v;
        self
    }
    pub const fn with_bp(mut self, v: u16) -> Self {
        self.mask |= CPU_PATCH_BP;
        self.bp = v;
        self
    }
    pub const fn with_si(mut self, v: u16) -> Self {
        self.mask |= CPU_PATCH_SI;
        self.si = v;
        self
    }
    pub const fn with_di(mut self, v: u16) -> Self {
        self.mask |= CPU_PATCH_DI;
        self.di = v;
        self
    }
    pub const fn with_es(mut self, v: u16) -> Self {
        self.mask |= CPU_PATCH_ES;
        self.es = v;
        self
    }
    pub const fn with_cs(mut self, v: u16) -> Self {
        self.mask |= CPU_PATCH_CS;
        self.cs = v;
        self
    }
    pub const fn with_ss(mut self, v: u16) -> Self {
        self.mask |= CPU_PATCH_SS;
        self.ss = v;
        self
    }
    pub const fn with_ds(mut self, v: u16) -> Self {
        self.mask |= CPU_PATCH_DS;
        self.ds = v;
        self
    }
    pub const fn with_ip(mut self, v: u16) -> Self {
        self.mask |= CPU_PATCH_IP;
        self.ip = v;
        self
    }
    pub const fn with_cs_ip(self, cs: u16, ip: u16) -> Self {
        self.with_cs(cs).with_ip(ip)
    }
    pub const fn with_flags(mut self, v: u16) -> Self {
        self.mask |= CPU_PATCH_FLAGS;
        self.flags = v;
        self
    }
}

pub struct Cpu {
    pub(super) cpu_model: CpuModel,
    pub(super) regs: [u16; 8],
    pub(super) seg_override: bool,
    pub(super) rep_type: u8,
    pub(super) hlt_state: bool,
    pub(super) seg_regs: [u16; 4usize],
    pub(super) ip: u16,
    pub(super) use_seg: u16,
    pub(super) use_seg_id: usize,
    pub(super) cf: u8,
    pub(super) pf: u8,
    pub(super) af: u8,
    pub(super) zf: u8,
    pub(super) sf: u8,
    pub(super) tf: u8,
    pub(super) ifl: u8,
    pub(super) df: u8,
    pub(super) of: u8,
    pub(super) md: u8,   // NEC V30 Mode Flag (bit 15): 1 = Native V30 mode
    pub(super) iopl: u8, // 80286 FLAGS bits 12..13 (Protected Mode only)
    pub(super) nt: u8,   // 80286 FLAGS bit 14 Nested Task (Protected Mode only)
    pub(super) cpl: u8,  // 80286 Current Privilege Level (0..=3)
    pub(super) msw: u16, // 80286 Machine Status Word (0xFFF0 | PE/MP/EM/TS)
    pub(super) seg_cache: [SegmentCache; 4],
    pub(super) gdtr: DescriptorTableReg,
    pub(super) idtr: DescriptorTableReg,
    pub(super) ldtr: u16,
    pub(super) ldtr_cache: SegmentCache,
    pub(super) tr: u16,
    pub(super) tr_cache: SegmentCache,
    pub(super) prefetch: PrefetchQueue,
    pub(super) rep_resume: Option<RepResumeState>,
    pub(super) current_opcode: u8,
    pub(super) faulted: bool,
    pub(super) exc_depth: u8,
    pub(super) fault_restore_sp: u16,
    pub(super) inst_len: u8,
    pub(super) mode: u8,
    pub(super) reg: u8,
    pub(super) rm: u8,
    pub(super) disp_16: u16,
    pub(super) trap_toggle: bool,
    pub(super) first_ip: u16,
    pub(super) cycles: u64,
    pub(super) skip_intr: bool,
}

impl Cpu {
    pub fn new() -> Cpu {
        let mut cpu = Cpu {
            cpu_model: CpuModel::V30,
            regs: [0; 8],
            seg_override: false,
            rep_type: REP_NONE,
            hlt_state: false,
            seg_regs: [0; 4usize],
            ip: 0,
            use_seg: 0,
            use_seg_id: REG_DS,
            cf: 0,
            pf: 0,
            af: 0,
            zf: 0,
            sf: 0,
            tf: 0,
            ifl: 0,
            df: 0,
            of: 0,
            md: 1,
            iopl: 0,
            nt: 0,
            cpl: 0,
            msw: MSW_UPPER_ONES,
            seg_cache: [SegmentCache::default(); 4],
            gdtr: DescriptorTableReg::default(),
            idtr: DescriptorTableReg {
                base: 0,
                limit: 0x03FF,
            },
            ldtr: 0,
            ldtr_cache: SegmentCache::invalid(),
            tr: 0,
            tr_cache: SegmentCache::invalid(),
            prefetch: PrefetchQueue::new(),
            rep_resume: None,
            current_opcode: 0,
            faulted: false,
            exc_depth: 0,
            fault_restore_sp: 0,
            inst_len: 0,
            mode: 0,
            reg: 0,
            rm: 0,
            disp_16: 0,
            trap_toggle: false,
            first_ip: 0,
            cycles: 0,
            skip_intr: false,
        };
        cpu.reset();
        cpu
    }

    pub fn set_cpu_model(&mut self, model: CpuModel) {
        self.cpu_model = model;
    }

    #[inline]
    pub fn cpu_model(&self) -> CpuModel {
        self.cpu_model
    }

    #[inline]
    pub fn is_i286(&self) -> bool {
        self.cpu_model == CpuModel::I286
    }

    #[inline]
    pub fn msw(&self) -> u16 {
        self.msw
    }

    #[inline]
    pub fn cpl(&self) -> u8 {
        self.cpl
    }

    #[inline]
    pub fn prefetch_len(&self) -> usize {
        self.prefetch.len()
    }

    pub fn ip(&self) -> u16 {
        self.ip
    }

    pub fn ifl(&self) -> u8 {
        self.ifl
    }

    pub fn trap_toggle(&self) -> bool {
        self.trap_toggle
    }

    pub fn seg_regs(&self, reg: usize) -> u16 {
        self.seg_regs[reg]
    }

    pub fn skip_intr(&mut self) -> bool {
        if self.skip_intr {
            self.skip_intr = false;
            return true;
        }
        false
    }

    pub fn set_hlt_state(&mut self, value: bool) {
        self.hlt_state = value;
    }

    pub fn set_trap_toggle(&mut self, value: bool) {
        self.trap_toggle = value;
    }

    pub fn tf(&self) -> u8 {
        self.tf
    }

    pub fn hltstate(&self) -> bool {
        self.hlt_state
    }

    pub fn first_ip(&self) -> u16 {
        self.first_ip
    }

    pub fn set_rep_type(&mut self, value: u8) {
        self.rep_type = value
    }

    pub fn set_seg_override(&mut self, value: bool) {
        self.seg_override = value;
    }

    pub fn set_use_seg(&mut self, value: u16) {
        self.use_seg = value;
    }

    pub fn set_first_ip(&mut self, value: u16) {
        self.first_ip = value;
    }

    /// Computes the current 24-bit physical PC (`CS.base + IP`) without side effects.
    #[inline]
    pub fn current_phys_pc(&self) -> u32 {
        match self.cpu_model {
            CpuModel::V30 => {
                (((self.seg_regs[REG_CS] as u32) << 4).wrapping_add(self.ip as u32)) & 0x0F_FFFF
            }
            CpuModel::I286 => self.seg_cache[REG_CS].base.wrapping_add(self.ip as u32) & 0xFF_FFFF,
        }
    }

    /// Computes the 24-bit physical address for an arbitrary `(cs_base, offset)` under current CPU model.
    #[inline]
    pub fn phys_pc_at(&self, offset: u16) -> u32 {
        match self.cpu_model {
            CpuModel::V30 => {
                (((self.seg_regs[REG_CS] as u32) << 4).wrapping_add(offset as u32)) & 0x0F_FFFF
            }
            CpuModel::I286 => self.seg_cache[REG_CS].base.wrapping_add(offset as u32) & 0xFF_FFFF,
        }
    }

    /// Captures a C-ABI-friendly POD snapshot of CPU architectural & hidden 80286 state.
    pub fn snapshot(&self) -> CpuSnapshot {
        let to_seg = |c: SegmentCache| SegmentCacheSnapshot {
            base: c.base,
            limit: c.limit,
            access: c.access,
            valid: u8::from(c.valid),
        };
        let (prefetch_bytes, prefetch_len) = self.prefetch.peek_bytes();
        CpuSnapshot {
            ax: self.regs[REG_AX],
            cx: self.regs[REG_CX],
            dx: self.regs[REG_DX],
            bx: self.regs[REG_BX],
            sp: self.regs[REG_SP],
            bp: self.regs[REG_BP],
            si: self.regs[REG_SI],
            di: self.regs[REG_DI],
            es: self.seg_regs[REG_ES],
            cs: self.seg_regs[REG_CS],
            ss: self.seg_regs[REG_SS],
            ds: self.seg_regs[REG_DS],
            ip: self.ip,
            first_ip: self.first_ip,
            flags: self.build_flags_word(),
            msw: self.msw,
            ldtr: self.ldtr,
            tr: self.tr,
            cpu_model: match self.cpu_model {
                CpuModel::V30 => CPU_MODEL_V30,
                CpuModel::I286 => CPU_MODEL_I286,
            },
            cpl: self.cpl,
            hlt_state: u8::from(self.hlt_state),
            trap_toggle: u8::from(self.trap_toggle),
            protected_mode: u8::from(self.is_protected_mode()),
            rep_type: self.rep_type,
            prefetch_len,
            _pad0: 0,
            prefetch_bytes,
            _pad1: 0,
            phys_pc: self.current_phys_pc(),
            gdtr: DescriptorTableSnapshot {
                base: self.gdtr.base,
                limit: self.gdtr.limit,
                _pad: 0,
            },
            idtr: DescriptorTableSnapshot {
                base: self.idtr.base,
                limit: self.idtr.limit,
                _pad: 0,
            },
            seg_cache: [
                to_seg(self.seg_cache[REG_ES]),
                to_seg(self.seg_cache[REG_CS]),
                to_seg(self.seg_cache[REG_SS]),
                to_seg(self.seg_cache[REG_DS]),
            ],
            ldtr_cache: to_seg(self.ldtr_cache),
            tr_cache: to_seg(self.tr_cache),
            cycles: self.cycles,
        }
    }

    pub fn reset(&mut self) {
        self.regs = [0; 8];
        self.seg_override = false;
        self.rep_type = REP_NONE;
        self.cf = 0;
        self.pf = 0;
        self.af = 0;
        self.zf = 0;
        self.sf = 0;
        self.tf = 0;
        self.ifl = 0;
        self.df = 0;
        self.of = 0;
        self.md = 1;
        self.iopl = 0;
        self.nt = 0;
        self.cpl = 0;
        self.msw = MSW_UPPER_ONES;
        self.gdtr = DescriptorTableReg {
            base: 0,
            limit: 0xFFFF,
        };
        self.idtr = DescriptorTableReg {
            base: 0,
            limit: 0x03FF,
        };
        self.ldtr = 0;
        self.ldtr_cache = SegmentCache::invalid();
        self.tr = 0;
        self.tr_cache = SegmentCache::invalid();
        self.prefetch.flush();
        self.rep_resume = None;
        self.current_opcode = 0;
        self.faulted = false;
        self.exc_depth = 0;
        self.fault_restore_sp = 0;
        self.inst_len = 0;
        self.hlt_state = false;
        self.trap_toggle = false;
        self.skip_intr = false;

        match self.cpu_model {
            CpuModel::V30 => {
                // NEC V30 reset: CS=0xFFFF, IP=0x0000, DS/ES/SS=0x0000, MD=1
                self.seg_regs = [0, 0xFFFF, 0, 0]; // [ES, CS, SS, DS]
                self.seg_cache = [
                    SegmentCache::real_mode(0),
                    SegmentCache::real_mode(0xFFFF),
                    SegmentCache::real_mode(0),
                    SegmentCache::real_mode(0),
                ];
                self.ip = 0x0000;
            }
            CpuModel::I286 => {
                // Intel 80286 reset: CS=0xF000 (hidden base 0xFF0000), IP=0xFFF0 -> phys 0xFFFFF0
                self.seg_regs = [0, 0xF000, 0, 0]; // [ES, CS, SS, DS]
                self.seg_cache = [
                    SegmentCache::real_mode(0),
                    SegmentCache::reset_cs_286(),
                    SegmentCache::real_mode(0),
                    SegmentCache::real_mode(0),
                ];
                self.ip = 0xFFF0;
            }
        }
        self.first_ip = self.ip;
        self.use_seg_id = REG_DS;
        self.use_seg = 0x0000;
    }

    pub fn hard_reset(&mut self) {
        self.reset();
        self.cycles = 0;
    }

    pub fn cycles(&self) -> u64 {
        self.cycles
    }

    pub fn add_cycles(&mut self, cycles: u64) {
        self.cycles += cycles;
    }

    #[cfg(debug_assertions)]
    pub fn debug_regs(&self) -> (u16, u16, u16, u16, u16, u16) {
        (
            self.regs[REG_AX],
            self.regs[REG_BX],
            self.regs[REG_CX],
            self.regs[REG_DX],
            self.seg_regs[REG_DS],
            self.seg_regs[REG_ES],
        )
    }

    pub(crate) fn reg16(&self, reg: usize) -> u16 {
        self.regs[reg]
    }

    pub(crate) fn set_seg_regs(&mut self, reg: usize, value: u16) {
        self.seg_regs[reg] = value;
        self.seg_cache[reg] = SegmentCache::real_mode(value);
        if reg == REG_CS {
            self.prefetch.flush();
        }
    }

    pub(crate) fn set_ip(&mut self, value: u16) {
        self.ip = value;
        self.prefetch.flush();
    }

    pub(crate) fn set_use_seg_id(&mut self, seg_id: usize) {
        self.use_seg_id = seg_id;
        self.use_seg = self.seg_regs[seg_id];
    }

    /// Initializes per-instruction transient state before prefix/opcode fetch.
    #[inline]
    pub(crate) fn begin_instruction(&mut self) {
        self.faulted = false;
        self.inst_len = 0;
        self.fault_restore_sp = self.regs[REG_SP];
        self.rep_type = REP_NONE;
        self.seg_override = false;
        self.use_seg_id = REG_DS;
        self.use_seg = self.seg_regs[REG_DS];
        self.first_ip = self.ip;
    }

    #[inline]
    pub(crate) fn begin_rep_continuation(&mut self, resume: RepResumeState) {
        self.faulted = false;
        self.inst_len = 0;
        self.fault_restore_sp = self.regs[REG_SP];
        self.rep_type = resume.rep_type;
        self.seg_override = resume.seg_override;
        self.use_seg_id = resume.use_seg_id;
        self.use_seg = self.seg_regs[resume.use_seg_id];
        self.first_ip = resume.first_ip;
        self.ip = resume.next_ip;
        self.current_opcode = resume.opcode;
        // Compensate for `add_string_cycles` subtracting `TimingType::Override`
        // (2 cycles on V30, 0 cycles on 80286) so per-iteration REP timing stays exact.
        self.add_cycles_type(TimingType::Override);
    }

    #[inline]
    pub(crate) fn take_rep_resume(&mut self) -> Option<RepResumeState> {
        self.rep_resume.take()
    }

    #[inline]
    pub(crate) fn peek_rep_resume(&self) -> Option<RepResumeState> {
        self.rep_resume
    }

    #[inline]
    pub(crate) fn set_current_opcode(&mut self, opcode: u8) {
        self.current_opcode = opcode;
    }

    #[inline]
    pub(crate) fn is_faulted(&self) -> bool {
        self.faulted
    }

    pub(crate) fn debug_snapshot(&self) -> String {
        let fl = self.build_flags_word();
        format!(
            "model={:?} CS:IP={:04X}:{:04X} SS:SP={:04X}:{:04X} DS={:04X} ES={:04X} \
             AX={:04X} BX={:04X} CX={:04X} DX={:04X} SI={:04X} DI={:04X} BP={:04X} \
             FLAGS={:04X}(IF={} ZF={} CF={} SF={} OF={} DF={} TF={}) HLT={} MSW={:04X} cyc={}",
            self.cpu_model,
            self.seg_regs[REG_CS],
            self.ip,
            self.seg_regs[REG_SS],
            self.regs[REG_SP],
            self.seg_regs[REG_DS],
            self.seg_regs[REG_ES],
            self.regs[REG_AX],
            self.regs[REG_BX],
            self.regs[REG_CX],
            self.regs[REG_DX],
            self.regs[REG_SI],
            self.regs[REG_DI],
            self.regs[REG_BP],
            fl,
            self.ifl,
            self.zf,
            self.cf,
            self.sf,
            self.of,
            self.df,
            self.tf,
            self.hlt_state,
            self.msw,
            self.cycles,
        )
    }

    #[inline]
    pub(super) fn reg8(&self, reg: usize) -> u8 {
        let word = self.regs[reg >> 1];
        if (reg & 1) == 0 {
            word as u8
        } else {
            (word >> 8) as u8
        }
    }

    #[inline]
    pub(super) fn set_reg8(&mut self, reg: usize, value: u8) {
        let w = &mut self.regs[reg >> 1];
        if (reg & 1) == 0 {
            *w = (*w & 0xFF00) | (value as u16);
        } else {
            *w = (*w & 0x00FF) | ((value as u16) << 8);
        }
    }

    pub(super) fn set_ifl(&mut self, value: u8) {
        self.ifl = value;
    }

    pub(super) fn set_tf(&mut self, value: u8) {
        self.tf = value;
    }

    pub(super) fn build_flags_word(&self) -> u16 {
        let base_flags = 0x0002
            | (self.cf as u16)
            | ((self.pf as u16) << 2)
            | ((self.af as u16) << 4)
            | ((self.zf as u16) << 6)
            | ((self.sf as u16) << 7)
            | ((self.tf as u16) << 8)
            | ((self.ifl as u16) << 9)
            | ((self.df as u16) << 10)
            | ((self.of as u16) << 11);

        match self.cpu_model {
            CpuModel::V30 => {
                // NEC V30 PSW: bits 12..14 always 1 (0x7000), bit 15 = MD (1 in Native mode)
                0x7000 | ((self.md as u16) << 15) | base_flags
            }
            CpuModel::I286 => {
                if self.is_protected_mode() {
                    // 80286 Protected Mode: bits 12..13 = IOPL, bit 14 = NT, bit 15 = 0
                    base_flags
                        | (((self.iopl & 0x03) as u16) << 12)
                        | (((self.nt & 0x01) as u16) << 14)
                } else {
                    // 80286 Real Mode: bits 12..15 always pushed as 0 (0x0000)
                    base_flags
                }
            }
        }
    }

    #[inline]
    pub(super) fn cycle_cost(&self, t: TimingType) -> u64 {
        match self.cpu_model {
            CpuModel::V30 => CYCLES_V30[t as usize],
            CpuModel::I286 => CYCLES_286[t as usize],
        }
    }

    #[inline]
    pub(super) fn add_cycles_type(&mut self, t: TimingType) {
        self.cycles += self.cycle_cost(t);
    }

    #[inline]
    pub(super) fn add_cycles_type_m(&mut self, reg_t: TimingType, mem_t: TimingType) {
        let t = if self.mode == 0b11 { reg_t } else { mem_t };
        self.cycles += self.cycle_cost(t);
    }

    pub(super) fn add_cycles_m(&mut self, reg_cyl: u64, mem_cyl: u64) {
        let cycles = if self.mode == 0b11 { reg_cyl } else { mem_cyl };
        self.cycles += cycles;
    }
}

/* these come from the MAME Project */
#[allow(unused)]
#[repr(u8)]
#[derive(Copy, Clone)]
pub(super) enum TimingType {
    Exception = 0,
    Iret = 1,
    Int3,
    IntImm,
    IntoNt,
    IntoT,
    Override,
    FlagOps,
    Lahf,
    Sahf,
    Aaa,
    Aas,
    Aam,
    Aad,
    Daa,
    Das,
    Cbw,
    Cwd,
    Hlt,
    LoadPtr,
    Lea,
    Nop,
    Wait,
    Xlat,
    JmpShort,
    JmpNear,
    JmpFar,
    JmpR16,
    JmpM16,
    JmpM32,
    CallNear,
    CallFar,
    CallR16,
    CallM16,
    CallM32,
    RetNear,
    RetFar,
    RetNearImm,
    RetFarImm,
    JccNt,
    JccT,
    JcxzNt,
    JcxzT,
    LoopNt,
    LoopT,
    LoopeNt,
    LoopeT,
    InImm8,
    InImm16,
    InDx8,
    InDx16,
    OutImm8,
    OutImm16,
    OutDx8,
    OutDx16,
    MovRr8,
    MovRm8,
    MovMr8,
    MovRi8,
    MovMi8,
    MovRr16,
    MovRm16,
    MovMr16,
    MovRi16,
    MovMi16,
    MovAm8,
    MovAm16,
    MovMa8,
    MovMa16,
    MovSr,
    MovSm,
    MovRs,
    MovMs,
    XchgRr8,
    XchgRm8,
    XchgRr16,
    XchgRm16,
    XchgAr16,
    PushR16,
    PushM16,
    PushSeg,
    Pushf,
    PopR16,
    PopM16,
    PopSeg,
    Popf,
    AluRr8,
    AluRm8,
    AluMr8,
    AluRi8,
    AluMi8,
    AluMi8Ro,
    AluRr16,
    AluRm16,
    AluMr16,
    AluRi16,
    AluMi16,
    AluMi16Ro,
    AluR16i8,
    AluM16i8,
    AluM16i8Ro,
    MulR8,
    MulR16,
    MulM8,
    MulM16,
    ImulR8,
    ImulR16,
    ImulM8,
    ImulM16,
    DivR8,
    DivR16,
    DivM8,
    DivM16,
    IdivR8,
    IdivR16,
    IdivM8,
    IdivM16,
    IncdecR8,
    IncdecR16,
    IncdecM8,
    IncdecM16,
    NegnotR8,
    NegnotR16,
    NegnotM8,
    NegnotM16,
    RotReg1,
    RotRegBase,
    RotRegBit,
    RotM8_1,
    RotM8Base,
    RotM8Bit,
    RotM16_1,
    RotM16Base,
    RotM16Bit,
    Cmps8,
    RepCmps8Base,
    RepCmps8Count,
    Cmps16,
    RepCmps16Base,
    RepCmps16Count,
    Scas8,
    RepScas8Base,
    RepScas8Count,
    Scas16,
    RepScas16Base,
    RepScas16Count,
    Lods8,
    RepLods8Base,
    RepLods8Count,
    Lods16,
    RepLods16Base,
    RepLods16Count,
    Stos8,
    RepStos8Base,
    RepStos8Count,
    Stos16,
    RepStos16Base,
    RepStos16Count,
    Movs8,
    RepMovs8Base,
    RepMovs8Count,
    Movs16,
    RepMovs16Base,
    RepMovs16Count,
    Ins8,
    RepIns8Base,
    RepIns8Count,
    Ins16,
    RepIns16Base,
    RepIns16Count,
    Outs8,
    RepOuts8Base,
    RepOuts8Count,
    Outs16,
    RepOuts16Base,
    RepOuts16Count,
    PushImm,
    Pusha,
    Popa,
    ImulRri8,
    ImulRmi8,
    ImulRri16,
    ImulRmi16,
    Enter0,
    Enter1,
    EnterBase,
    EnterCount,
    Leave,
    Bound,
    /* NEC V30 0x0F extended instructions */
    Test1ClReg,
    Test1ClMem,
    Test1ImmReg,
    Test1ImmMem,
    Clr1ClReg,
    Clr1ClMem,
    Clr1ImmReg,
    Clr1ImmMem,
    SetNot1ClReg,
    SetNot1ClMem,
    SetNot1ImmReg,
    SetNot1ImmMem,
    Bcd4sBase,
    Bcd4sByte,
    Rol4Reg,
    Rol4Mem,
    Ror4Reg,
    Ror4Mem,
    InsBitReg,
    InsBitImm,
    ExtBitReg,
    ExtBitImm,
    Brkem,
}

pub(super) const CYCLES_V30: [u64; 212] = [
    50, 39, /* exception, IRET */
    0, 0, 3, 2, /* INT3 (+50=50), INT imm (+50=50), INTO nt (3), INTO t (+50=52) */
    2, /* segment / REP / LOCK prefix overrides */
    2, 3, 3, /* flag operations, LAHF, SAHF */
    7, 7, 15, 7, /* arithmetic adjusts: AAA, AAS, AAM, AAD */
    3, 3, /* decimal adjusts: DAA, DAS */
    2, 4, /* sign extension: CBW, CWD */
    2, 18, 4, 3, 5, 9, /* misc: HLT, LES/LDS, LEA, NOP, WAIT, XLAT */
    12, 15, 27, /* direct JMPs: short, near, far */
    13, 15, 26, /* indirect JMPs: r16, m16, m32 */
    24, 21, /* direct CALLs: near, far */
    16, 20, 26, /* indirect CALLs: r16, m16, m32 */
    19, 29, 24, 32, /* returns: RET near, RET far, RET near imm, RET far imm */
    4, 10, 5, 13, /* conditional JMPs: Jcc nt/t, JCXZ nt/t */
    5, 13, 5, 14, /* loops: LOOP nt/t, LOOPE/LOOPNE nt/t */
    9, 9, 8, 8, /* port reads: IN imm8/16, IN DX 8/16 */
    8, 8, 8, 8, /* port writes: OUT imm8/16, OUT DX 8/16 */
    2, 11, 9, /* move, 8-bit: r<-r, r<-m, m<-r */
    4, 11, /* move, 8-bit immediate: r<-i, m<-i */
    2, 11, 9, /* move, 16-bit: r<-r, r<-m, m<-r */
    4, 15, /* move, 16-bit immediate: r<-i, m<-i */
    10, 10, 9, 9, /* move, AL/AX memory: AL<-m, AX<-m, m<-AL, m<-AX */
    2, 11, 2, 10, /* move, segment registers: s<-r, s<-m, r<-s, m<-s */
    3, 16, /* exchange, 8-bit: r<->r, r<->m */
    3, 16, 3, /* exchange, 16-bit: r<->r, r<->m, AX<->r */
    8, 16, 8, 8, /* pushes: r16, m16, seg, flags */
    8, 21, 8, 8, /* pops: r16, m16, seg, flags */
    2, 11, 16, /* ALU ops, 8-bit: r<-r, r<-m, m<-r */
    4, 18, 13, /* ALU ops, 8-bit immediate: r<-i, m<-i, m<-i(CMP/TEST) */
    2, 11, 16, /* ALU ops, 16-bit: r<-r, r<-m, m<-r */
    4, 18, 13, /* ALU ops, 16-bit immediate: r<-i, m<-i, m<-i(CMP/TEST) */
    4, 18, 13, /* ALU ops, 16-bit w/8-bit immediate: r<-i8, m<-i8, m<-i8(CMP) */
    30, 30, 36, 36, /* MUL: r8, r16, m8, m16 */
    47, 47, 53, 53, /* IMUL: r8, r16, m8, m16 */
    25, 25, 31, 31, /* DIV: r8, r16, m8, m16 */
    43, 43, 49, 49, /* IDIV: r8, r16, m8, m16 */
    2, 2, 16, 16, /* INC/DEC: r8, r16, m8, m16 */
    2, 2, 16, 16, /* NEG/NOT: r8, r16, m8, m16 */
    2, 7, 1, /* reg shift/rotate: 1, base, per-bit */
    16, 19, 1, /* m8 shift/rotate: 1, base, per-bit */
    16, 19, 1, /* m16 shift/rotate: 1, base, per-bit */
    14, 7, 14, /* CMPS 8-bit: single, REP base, REP per-iter */
    14, 7, 14, /* CMPS 16-bit */
    11, 7, 9, /* SCAS 8-bit */
    11, 7, 9, /* SCAS 16-bit */
    9, 7, 9, /* LODS 8-bit */
    9, 7, 9, /* LODS 16-bit */
    8, 7, 4, /* STOS 8-bit */
    8, 7, 4, /* STOS 16-bit */
    11, 7, 8, /* MOVS 8-bit */
    11, 7, 8, /* MOVS 16-bit */
    10, 7, 8, /* INS 8-bit */
    10, 7, 10, /* INS 16-bit */
    10, 7, 8, /* OUTS 8-bit */
    10, 7, 10, /* OUTS 16-bit */
    8, 35, 43, /* PUSH immediate, PUSHA(PUSH R), POPA(POP R) */
    34, 40, /* IMUL immediate 8-bit: r, m */
    42, 48, /* IMUL immediate 16-bit: r, m */
    23, 39, 23, 16, 8,  /* ENTER(PREPARE) 0/1/base/per-level, LEAVE(DISPOSE) */
    20, /* BOUND(CHKIND) */
    /* --- NEC V30 (0x0F) extended instructions --- */
    3, 12, 4, 13, /* TEST1: CL reg/mem, imm reg/mem */
    5, 14, 6, 15, /* CLR1:  CL reg/mem, imm reg/mem */
    4, 14, 5, 15, /* SET1/NOT1: CL reg/mem, imm reg/mem */
    7, 19, /* ADD4S/SUB4S/CMP4S: base, per-byte */
    13, 28, 17, 32, /* ROL4 reg/mem, ROR4 reg/mem */
    113, 87, 55, 44, /* INS reg/imm, EXT reg/imm */
    50, /* BRKEM */
];
