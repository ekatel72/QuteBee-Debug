// SPDX-License-Identifier: GPL-2.0-or-later

use crate::trace::TraceRecorder;
use qutebee_core::emu_api::{
    DmaTransferEvent, ExecutionObserver, InstructionEvent, InstructionPostEvent, IoAccessEvent,
    IoTarget, IrqDeliveredEvent, IrqEvent, MemoryAccessEvent, ObserverControl, SoftwareIntEvent,
};

/// Reserved internal break ID used by `DebugSession::step_over`.
pub const INTERNAL_STEP_OVER_BP_ID: u32 = 0xFFFF_FFFE;

/// Read / Write access bitmask for memory watchpoints and I/O breakpoints.
pub const ACCESS_READ: u8 = 1 << 0;
pub const ACCESS_WRITE: u8 = 1 << 1;
pub const ACCESS_READ_WRITE: u8 = ACCESS_READ | ACCESS_WRITE;

/// I/O target filter for I/O port breakpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IoTargetFilter {
    #[default]
    Any,
    Onboard,
    CbusAny,
    CbusSlot(u8),
    Unmapped,
}

impl IoTargetFilter {
    #[inline]
    pub fn matches(self, target: IoTarget) -> bool {
        match (self, target) {
            (Self::Any, _) => true,
            (Self::Onboard, IoTarget::Onboard) => true,
            (Self::CbusAny, IoTarget::Cbus(_)) => true,
            (Self::CbusSlot(expected), IoTarget::Cbus(actual)) => expected == actual,
            (Self::Unmapped, IoTarget::Unmapped) => true,
            _ => false,
        }
    }
}

/// Breakpoint / watchpoint matching condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakpointKind {
    /// Execution breakpoint matching `CS:IP` (works in both Real Mode and 286 Protected Mode).
    ExecCsIp { cs: u16, ip: u16 },
    /// Execution breakpoint matching 24-bit physical instruction address `phys_pc`.
    ExecPhys { phys_pc: u32 },
    /// Memory watchpoint on inclusive 24-bit physical address range `[start_phys..=end_phys]`.
    Memory {
        start_phys: u32,
        end_phys: u32,
        access_mask: u8,
        /// When `false` (default), instruction fetches (`is_fetch == true`) are ignored.
        include_fetch: bool,
    },
    /// I/O port breakpoint on inclusive port range `[port_start..=port_end]`.
    Io {
        port_start: u16,
        port_end: u16,
        access_mask: u8,
        target: IoTargetFilter,
    },
    /// Software interrupt breakpoint (`INT imm8`, `INT 3`, `INTO`) with optional `AH`/`AX` filter.
    SoftInt {
        int_num: u8,
        ah: Option<u8>,
        ax: Option<u16>,
    },
    /// Hardware IRQ breakpoint (`irq = 0..=15`, or `0xFF` for any IRQ).
    Irq {
        irq: u8,
        on_raised: bool,
        on_delivered: bool,
    },
}

/// Registered breakpoint or watchpoint entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Breakpoint {
    pub id: u32,
    pub kind: BreakpointKind,
    pub enabled: bool,
    /// When `true`, automatically removed once it triggers a break.
    pub temporary: bool,
    /// Number of matching hits to ignore before triggering a break.
    pub ignore_count: u32,
    /// Total matching hits observed since registration.
    pub hit_count: u64,
}

/// Selected static-dispatch observer tier for `EmuCore`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObserverTier {
    /// Zero breakpoints & tracing disabled -> `NoopObserver` (zero cost).
    None,
    /// Only instruction-level hooks needed -> `ExecOnlyObserver`.
    ExecOnly,
    /// Instruction + interrupt hooks needed -> `ExecIntObserver`.
    ExecInt,
    /// Memory, I/O, or DMA hooks needed -> `FullDebugObserver`.
    Full,
}

/// Table storing active breakpoints and watchpoints with fast category queries.
#[derive(Debug, Default)]
pub struct BreakpointTable {
    next_id: u32,
    entries: Vec<Breakpoint>,
}

impl BreakpointTable {
    pub fn new() -> Self {
        Self {
            next_id: 1,
            entries: Vec::new(),
        }
    }

    pub fn add(
        &mut self,
        kind: BreakpointKind,
        enabled: bool,
        temporary: bool,
        ignore_count: u32,
    ) -> u32 {
        let id = self.allocate_id();
        self.entries.push(Breakpoint {
            id,
            kind,
            enabled,
            temporary,
            ignore_count,
            hit_count: 0,
        });
        id
    }

    /// Inserts or replaces an internal breakpoint with an explicit reserved ID (e.g. `step_over`).
    pub(crate) fn insert_internal(&mut self, id: u32, kind: BreakpointKind) {
        self.remove(id);
        self.entries.push(Breakpoint {
            id,
            kind,
            enabled: true,
            temporary: true,
            ignore_count: 0,
            hit_count: 0,
        });
    }

    pub fn remove(&mut self, id: u32) -> bool {
        let before = self.entries.len();
        self.entries.retain(|bp| bp.id != id);
        self.entries.len() != before
    }

    pub fn set_enabled(&mut self, id: u32, enabled: bool) -> bool {
        if let Some(bp) = self.entries.iter_mut().find(|bp| bp.id == id) {
            bp.enabled = enabled;
            return true;
        }
        false
    }

    pub fn clear_all(&mut self) {
        self.entries.clear();
    }

    pub fn get(&self, id: u32) -> Option<&Breakpoint> {
        self.entries.iter().find(|bp| bp.id == id)
    }

    /// Lists all user-visible breakpoints (excludes reserved internal IDs).
    pub fn list(&self) -> Vec<Breakpoint> {
        self.entries
            .iter()
            .copied()
            .filter(|bp| bp.id < INTERNAL_STEP_OVER_BP_ID)
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn allocate_id(&mut self) -> u32 {
        if self.next_id == 0 || self.next_id >= INTERNAL_STEP_OVER_BP_ID {
            self.next_id = 1;
        }
        while self.entries.iter().any(|bp| bp.id == self.next_id) {
            self.next_id = self.next_id.wrapping_add(1);
            if self.next_id == 0 || self.next_id >= INTERNAL_STEP_OVER_BP_ID {
                self.next_id = 1;
            }
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        id
    }

    fn compute_needs(&self) -> (bool, bool, bool, bool) {
        let mut need_exec = false;
        let mut need_int = false;
        let mut need_mem = false;
        let mut need_io = false;
        for bp in &self.entries {
            if !bp.enabled {
                continue;
            }
            match bp.kind {
                BreakpointKind::ExecCsIp { .. } | BreakpointKind::ExecPhys { .. } => {
                    need_exec = true;
                }
                BreakpointKind::SoftInt { .. } | BreakpointKind::Irq { .. } => {
                    need_int = true;
                }
                BreakpointKind::Memory { .. } => {
                    need_mem = true;
                }
                BreakpointKind::Io { .. } => {
                    need_io = true;
                }
            }
        }
        (need_exec, need_int, need_mem, need_io)
    }

    #[inline]
    fn evaluate_hit(&mut self, idx: usize) -> Option<u32> {
        let bp = &mut self.entries[idx];
        bp.hit_count = bp.hit_count.saturating_add(1);
        if bp.ignore_count > 0 {
            bp.ignore_count -= 1;
            return None;
        }
        let id = bp.id;
        let temporary = bp.temporary;
        if temporary {
            self.entries.remove(idx);
        }
        Some(id)
    }

    #[inline]
    pub(crate) fn check_exec(&mut self, evt: &InstructionEvent) -> Option<u32> {
        for idx in 0..self.entries.len() {
            let bp = self.entries[idx];
            if !bp.enabled {
                continue;
            }
            let matched = match bp.kind {
                BreakpointKind::ExecCsIp { cs, ip } => evt.cs == cs && evt.ip == ip,
                BreakpointKind::ExecPhys { phys_pc } => evt.phys_pc == phys_pc,
                _ => false,
            };
            if matched {
                if let Some(id) = self.evaluate_hit(idx) {
                    return Some(id);
                }
            }
        }
        None
    }

    #[inline]
    pub(crate) fn check_memory(&mut self, evt: &MemoryAccessEvent) -> Option<u32> {
        let bit = if evt.is_write {
            ACCESS_WRITE
        } else {
            ACCESS_READ
        };
        let access_end = evt
            .phys_addr24
            .saturating_add(u32::from(evt.width.saturating_sub(1)));
        for idx in 0..self.entries.len() {
            let bp = self.entries[idx];
            if !bp.enabled {
                continue;
            }
            if let BreakpointKind::Memory {
                start_phys,
                end_phys,
                access_mask,
                include_fetch,
            } = bp.kind
            {
                if evt.is_fetch && !include_fetch {
                    continue;
                }
                if (access_mask & bit) == 0 {
                    continue;
                }
                if evt.phys_addr24 <= end_phys && access_end >= start_phys {
                    if let Some(id) = self.evaluate_hit(idx) {
                        return Some(id);
                    }
                }
            }
        }
        None
    }

    #[inline]
    pub(crate) fn check_io(&mut self, evt: &IoAccessEvent) -> Option<u32> {
        let bit = if evt.is_write {
            ACCESS_WRITE
        } else {
            ACCESS_READ
        };
        for idx in 0..self.entries.len() {
            let bp = self.entries[idx];
            if !bp.enabled {
                continue;
            }
            if let BreakpointKind::Io {
                port_start,
                port_end,
                access_mask,
                target,
            } = bp.kind
            {
                if (access_mask & bit) == 0 {
                    continue;
                }
                if evt.port >= port_start && evt.port <= port_end && target.matches(evt.target) {
                    if let Some(id) = self.evaluate_hit(idx) {
                        return Some(id);
                    }
                }
            }
        }
        None
    }

    #[inline]
    pub(crate) fn check_soft_int(&mut self, evt: &SoftwareIntEvent) -> Option<u32> {
        let evt_ah = (evt.ax >> 8) as u8;
        for idx in 0..self.entries.len() {
            let bp = self.entries[idx];
            if !bp.enabled {
                continue;
            }
            if let BreakpointKind::SoftInt { int_num, ah, ax } = bp.kind {
                if evt.int_num != int_num {
                    continue;
                }
                if let Some(expected_ah) = ah {
                    if evt_ah != expected_ah {
                        continue;
                    }
                }
                if let Some(expected_ax) = ax {
                    if evt.ax != expected_ax {
                        continue;
                    }
                }
                if let Some(id) = self.evaluate_hit(idx) {
                    return Some(id);
                }
            }
        }
        None
    }

    #[inline]
    pub(crate) fn check_irq_raised(&mut self, evt: &IrqEvent) -> Option<u32> {
        for idx in 0..self.entries.len() {
            let bp = self.entries[idx];
            if !bp.enabled {
                continue;
            }
            if let BreakpointKind::Irq { irq, on_raised, .. } = bp.kind {
                if on_raised && (irq == 0xFF || irq == evt.irq) {
                    if let Some(id) = self.evaluate_hit(idx) {
                        return Some(id);
                    }
                }
            }
        }
        None
    }

    #[inline]
    pub(crate) fn check_irq_delivered(&mut self, evt: &IrqDeliveredEvent) -> Option<u32> {
        for idx in 0..self.entries.len() {
            let bp = self.entries[idx];
            if !bp.enabled {
                continue;
            }
            if let BreakpointKind::Irq {
                irq, on_delivered, ..
            } = bp.kind
            {
                if on_delivered && (irq == 0xFF || irq == evt.irq) {
                    if let Some(id) = self.evaluate_hit(idx) {
                        return Some(id);
                    }
                }
            }
        }
        None
    }
}

/// Shared mutable debugger state owned by `DebugSession` separately from `EmuCore`.
#[derive(Debug, Default)]
pub(crate) struct DebugEngineState {
    pub breakpoints: BreakpointTable,
    pub trace: TraceRecorder,
    /// PC `(cs, ip, phys_pc)` where a user pre-instruction execution BP last fired.
    pub last_exec_break_pc: Option<(u16, u16, u32)>,
    /// Latest CPU cycle counter observed for stamping bus/interrupt trace records.
    pub latest_cycles: u64,
}

impl DebugEngineState {
    pub fn new() -> Self {
        Self {
            breakpoints: BreakpointTable::new(),
            trace: TraceRecorder::new(),
            last_exec_break_pc: None,
            latest_cycles: 0,
        }
    }

    pub fn observer_tier(&self) -> ObserverTier {
        let (bp_exec, bp_int, bp_mem, bp_io) = self.breakpoints.compute_needs();
        let tr_exec = self.trace.wants_exec();
        let tr_io = self.trace.wants_io();
        let tr_int = self.trace.wants_int();
        let tr_dma = self.trace.wants_dma();

        if bp_mem || bp_io || tr_io || tr_dma {
            ObserverTier::Full
        } else if bp_int || tr_int {
            ObserverTier::ExecInt
        } else if bp_exec || tr_exec {
            ObserverTier::ExecOnly
        } else {
            ObserverTier::None
        }
    }

    #[inline]
    fn handle_instruction_pre(
        &mut self,
        evt: &InstructionEvent,
        skip_first_exec_bp: &mut bool,
    ) -> ObserverControl {
        self.latest_cycles = evt.cycles;
        if *skip_first_exec_bp {
            *skip_first_exec_bp = false;
            self.last_exec_break_pc = None;
            return ObserverControl::Continue;
        }
        if let Some((b_cs, b_ip, b_phys)) = self.last_exec_break_pc.take() {
            if evt.cs == b_cs && evt.ip == b_ip && evt.phys_pc == b_phys {
                return ObserverControl::Continue;
            }
        }
        if let Some(id) = self.breakpoints.check_exec(evt) {
            if id < INTERNAL_STEP_OVER_BP_ID {
                self.last_exec_break_pc = Some((evt.cs, evt.ip, evt.phys_pc));
            }
            return ObserverControl::Break(id);
        }
        ObserverControl::Continue
    }

    #[inline]
    fn handle_instruction_post(&mut self, evt: &InstructionPostEvent) -> ObserverControl {
        self.latest_cycles = evt.total_cycles;
        self.trace.record_exec(evt);
        ObserverControl::Continue
    }

    #[inline]
    fn handle_hlt_skip(&mut self, skip_cycles: u64) {
        self.latest_cycles = self.latest_cycles.saturating_add(skip_cycles);
    }

    #[inline]
    fn handle_soft_int(&mut self, evt: &SoftwareIntEvent) -> ObserverControl {
        self.trace.record_soft_int(self.latest_cycles, evt);
        if let Some(id) = self.breakpoints.check_soft_int(evt) {
            return ObserverControl::Break(id);
        }
        ObserverControl::Continue
    }

    #[inline]
    fn handle_irq_raised(&mut self, evt: &IrqEvent) -> ObserverControl {
        self.trace.record_irq_raised(self.latest_cycles, evt);
        if let Some(id) = self.breakpoints.check_irq_raised(evt) {
            return ObserverControl::Break(id);
        }
        ObserverControl::Continue
    }

    #[inline]
    fn handle_irq_delivered(&mut self, evt: &IrqDeliveredEvent) -> ObserverControl {
        self.trace.record_irq_delivered(self.latest_cycles, evt);
        if let Some(id) = self.breakpoints.check_irq_delivered(evt) {
            return ObserverControl::Break(id);
        }
        ObserverControl::Continue
    }

    #[inline]
    fn handle_memory(&mut self, evt: &MemoryAccessEvent) -> ObserverControl {
        if let Some(id) = self.breakpoints.check_memory(evt) {
            return ObserverControl::Break(id);
        }
        ObserverControl::Continue
    }

    #[inline]
    fn handle_io(&mut self, evt: &IoAccessEvent) -> ObserverControl {
        self.trace.record_io(self.latest_cycles, evt);
        if let Some(id) = self.breakpoints.check_io(evt) {
            return ObserverControl::Break(id);
        }
        ObserverControl::Continue
    }

    #[inline]
    fn handle_dma(&mut self, evt: &DmaTransferEvent) -> ObserverControl {
        self.trace.record_dma(self.latest_cycles, evt);
        ObserverControl::Continue
    }
}

/// Static-dispatch observer for instruction-only breakpoints / exec trace.
pub(crate) struct ExecOnlyObserver<'a> {
    pub state: &'a mut DebugEngineState,
    pub skip_first_exec_bp: bool,
}

impl ExecutionObserver for ExecOnlyObserver<'_> {
    const WANTS_INSTRUCTION: bool = true;
    const WANTS_MEMORY: bool = false;
    const WANTS_IO: bool = false;
    const WANTS_INTERRUPT: bool = false;
    const WANTS_DMA: bool = false;

    #[inline]
    fn on_instruction_pre(&mut self, evt: &InstructionEvent) -> ObserverControl {
        self.state
            .handle_instruction_pre(evt, &mut self.skip_first_exec_bp)
    }

    #[inline]
    fn on_instruction_post(&mut self, evt: &InstructionPostEvent) -> ObserverControl {
        self.state.handle_instruction_post(evt)
    }

    #[inline]
    fn on_hlt_skip(&mut self, skip_cycles: u64) {
        self.state.handle_hlt_skip(skip_cycles);
    }
}

/// Static-dispatch observer for instruction + INT/IRQ breakpoints & trace.
pub(crate) struct ExecIntObserver<'a> {
    pub state: &'a mut DebugEngineState,
    pub skip_first_exec_bp: bool,
}

impl ExecutionObserver for ExecIntObserver<'_> {
    const WANTS_INSTRUCTION: bool = true;
    const WANTS_MEMORY: bool = false;
    const WANTS_IO: bool = false;
    const WANTS_INTERRUPT: bool = true;
    const WANTS_DMA: bool = false;

    #[inline]
    fn on_instruction_pre(&mut self, evt: &InstructionEvent) -> ObserverControl {
        self.state
            .handle_instruction_pre(evt, &mut self.skip_first_exec_bp)
    }

    #[inline]
    fn on_instruction_post(&mut self, evt: &InstructionPostEvent) -> ObserverControl {
        self.state.handle_instruction_post(evt)
    }

    #[inline]
    fn on_hlt_skip(&mut self, skip_cycles: u64) {
        self.state.handle_hlt_skip(skip_cycles);
    }

    #[inline]
    fn on_software_int(&mut self, evt: &SoftwareIntEvent) -> ObserverControl {
        self.state.handle_soft_int(evt)
    }

    #[inline]
    fn on_irq_raised(&mut self, evt: &IrqEvent) -> ObserverControl {
        self.state.handle_irq_raised(evt)
    }

    #[inline]
    fn on_irq_delivered(&mut self, evt: &IrqDeliveredEvent) -> ObserverControl {
        self.state.handle_irq_delivered(evt)
    }
}

/// Full static-dispatch observer enabling memory watchpoints, I/O, INT/IRQ, and DMA hooks.
pub(crate) struct FullDebugObserver<'a> {
    pub state: &'a mut DebugEngineState,
    pub skip_first_exec_bp: bool,
}

impl ExecutionObserver for FullDebugObserver<'_> {
    const WANTS_INSTRUCTION: bool = true;
    const WANTS_MEMORY: bool = true;
    const WANTS_IO: bool = true;
    const WANTS_INTERRUPT: bool = true;
    const WANTS_DMA: bool = true;

    #[inline]
    fn on_instruction_pre(&mut self, evt: &InstructionEvent) -> ObserverControl {
        self.state
            .handle_instruction_pre(evt, &mut self.skip_first_exec_bp)
    }

    #[inline]
    fn on_instruction_post(&mut self, evt: &InstructionPostEvent) -> ObserverControl {
        self.state.handle_instruction_post(evt)
    }

    #[inline]
    fn on_hlt_skip(&mut self, skip_cycles: u64) {
        self.state.handle_hlt_skip(skip_cycles);
    }

    #[inline]
    fn on_memory_access(&mut self, evt: &MemoryAccessEvent) -> ObserverControl {
        self.state.handle_memory(evt)
    }

    #[inline]
    fn on_io_access(&mut self, evt: &IoAccessEvent) -> ObserverControl {
        self.state.handle_io(evt)
    }

    #[inline]
    fn on_software_int(&mut self, evt: &SoftwareIntEvent) -> ObserverControl {
        self.state.handle_soft_int(evt)
    }

    #[inline]
    fn on_irq_raised(&mut self, evt: &IrqEvent) -> ObserverControl {
        self.state.handle_irq_raised(evt)
    }

    #[inline]
    fn on_irq_delivered(&mut self, evt: &IrqDeliveredEvent) -> ObserverControl {
        self.state.handle_irq_delivered(evt)
    }

    #[inline]
    fn on_dma_transfer(&mut self, evt: &DmaTransferEvent) -> ObserverControl {
        self.state.handle_dma(evt)
    }
}
