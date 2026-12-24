// SPDX-License-Identifier: GPL-2.0-or-later
//
// Zero-cost execution observation hooks and fine-grained execution control types.
// Designed for static dispatch (`NoopObserver` folds away completely at compile time)
// while enabling breakpoints, memory/I/O/C-Bus/IRQ/INT/DMA tracing, and live profiling.

/// Bitmask flags controlling which bus-level events `DataBus` buffers during an instruction.
pub(crate) const OBS_MEM: u8 = 0x01;
pub(crate) const OBS_IO: u8 = 0x02;
pub(crate) const OBS_INT: u8 = 0x04;
pub(crate) const OBS_DMA: u8 = 0x08;

/// Reason why a fine-grained execution call (`step_instruction` / `run_cycles` / `run_frame`) stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    /// Completed the full 1-frame cycle budget.
    FrameComplete,
    /// Reached or exceeded the requested `max_cycles` budget.
    CycleBudget,
    /// Completed one instruction in `step_instruction`.
    StepComplete,
    /// Stopped immediately by an `ExecutionObserver` returning `ObserverControl::Break(reason_id)`.
    ObserverBreak(u32),
    /// CPU is in `HLT` state (returned by `step_instruction`, or when `RunOptions::stop_on_halt` is set).
    CpuHalted,
    /// CPU software/port reset (`OUT 0xF0`) or triple fault occurred when `RunOptions::stop_on_cpu_reset` is set.
    CpuReset,
}

/// Summary returned by every execution API (`step_instruction`, `run_cycles`, `run_frame`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunResult {
    pub stop_reason: StopReason,
    pub executed_instructions: u64,
    pub executed_cycles: u64,
}

impl Default for RunResult {
    fn default() -> Self {
        Self {
            stop_reason: StopReason::FrameComplete,
            executed_instructions: 0,
            executed_cycles: 0,
        }
    }
}

/// Additional stop-condition flags for `execute_with_observer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RunOptions {
    /// Stop and return `StopReason::CpuHalted` when the CPU is in `HLT` instead of fast-forwarding cycles.
    pub stop_on_halt: bool,
    /// Stop and return `StopReason::CpuReset` when `OUT 0xF0` (CPU reset request) or triple fault executes.
    /// Keep `false` during normal PC-98 80286 execution where BIOS/HIMEM uses `OUT 0xF0` to exit Protected Mode.
    pub stop_on_cpu_reset: bool,
}

/// Execution budget mode used internally by `Machine::execute_with_observer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionLimit {
    /// Execute until the current video frame budget (`Timing::remaining_cycles()`) reaches 0.
    Frame,
    /// Execute until at least `max_cycles` CPU cycles have elapsed.
    Cycles(u64),
    /// Execute a single instruction (or advance 1 cycle if halted).
    SingleStep,
}

/// Control directive returned by `ExecutionObserver` callbacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ObserverControl {
    #[default]
    Continue,
    /// Halt execution immediately and report `StopReason::ObserverBreak(id)`.
    Break(u32),
}

impl ObserverControl {
    #[inline]
    pub const fn break_id(self) -> Option<u32> {
        match self {
            ObserverControl::Continue => None,
            ObserverControl::Break(id) => Some(id),
        }
    }
}

/// Classification of an I/O port access target on the PC-9801 bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IoTarget {
    #[default]
    Onboard,
    /// Expansion board installed in logical C-Bus slot `0..8`.
    Cbus(u8),
    /// Unmapped I/O port (open bus, reads return `0xFF`).
    Unmapped,
}

/// DMA transfer direction from the 8237A DMAC's perspective.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DmaDirection {
    Verify,
    /// Peripheral -> RAM (DMAC mode `0x04`).
    WriteToMemory,
    /// RAM -> Peripheral (DMAC mode `0x08`).
    ReadFromMemory,
}

/// Event delivered before an instruction executes (`CS:IP` points to the first byte/prefix).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstructionEvent {
    pub cs: u16,
    pub ip: u16,
    pub phys_pc: u32,
    /// First byte at `CS:IP` (or resumed string opcode during `REP` continuation).
    pub opcode: u8,
    /// Cumulative CPU cycle count immediately before this instruction.
    pub cycles: u64,
}

/// Event delivered immediately after an instruction finishes executing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstructionPostEvent {
    pub cs: u16,
    pub ip: u16,
    pub phys_pc: u32,
    /// Primary opcode byte executed (after segment/REP/LOCK prefixes).
    pub opcode: u8,
    /// CPU cycles consumed by this instruction (including I/O wait & DMA bus hold).
    pub cycles: u64,
    /// Cumulative CPU cycle count after this instruction.
    pub total_cycles: u64,
}

/// Memory read/write event observed on `DataBus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryAccessEvent {
    pub phys_addr24: u32,
    /// Access width in bytes (`1` or `2`).
    pub width: u8,
    pub value: u16,
    pub is_write: bool,
    /// True when triggered by instruction stream prefetch/fetch rather than a data operand access.
    pub is_fetch: bool,
}

/// I/O port read/write event observed on `DataBus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IoAccessEvent {
    pub port: u16,
    /// Access width in bytes (`1` or `2`).
    pub width: u8,
    pub value: u16,
    pub is_write: bool,
    pub target: IoTarget,
}

/// Hardware IRQ assertion event (`PIC::doirq`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IrqEvent {
    pub irq: u8,
}

/// Hardware IRQ delivery event (CPU acknowledging PIC vector or single-step INT 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IrqDeliveredEvent {
    /// Hardware IRQ line (`0..=15`), or `0xFF` for non-PIC traps (e.g. TF single-step INT 1).
    pub irq: u8,
    pub vector: u8,
}

/// Software interrupt event (`INT imm8`, `INT 3`, `INTO`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SoftwareIntEvent {
    pub int_num: u8,
    pub ax: u16,
    pub cs: u16,
    pub ip: u16,
}

/// Single-byte 8237A DMA transfer event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DmaTransferEvent {
    pub ch: u8,
    pub phys_addr24: u32,
    pub byte_val: u8,
    pub dir: DmaDirection,
    pub is_tc: bool,
}

/// Internal buffered bus event recorded by `DataBus` only when `observe_mask != 0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BusEvent {
    Memory(MemoryAccessEvent),
    Io(IoAccessEvent),
    IrqRaised(IrqEvent),
    SoftwareInt(SoftwareIntEvent),
    Dma(DmaTransferEvent),
}

/// Static-dispatch observation and breakpoint hook trait.
///
/// Implementors override only the capability constants (`WANTS_*`) and callbacks they need.
/// Unneeded hooks are eliminated at compile time via monomorphization.
pub trait ExecutionObserver {
    /// Set `true` to receive `on_instruction_pre`, `on_instruction_post`, and `on_hlt_skip`.
    const WANTS_INSTRUCTION: bool = true;
    /// Set `true` to receive `on_memory_access`.
    const WANTS_MEMORY: bool = false;
    /// Set `true` to receive `on_io_access`.
    const WANTS_IO: bool = false;
    /// Set `true` to receive `on_irq_raised`, `on_irq_delivered`, and `on_software_int`.
    const WANTS_INTERRUPT: bool = false;
    /// Set `true` to receive `on_dma_transfer`.
    const WANTS_DMA: bool = false;

    /// Called immediately before fetching/executing an instruction.
    /// Returning `ObserverControl::Break(id)` stops execution BEFORE the instruction runs.
    #[inline]
    fn on_instruction_pre(&mut self, _evt: &InstructionEvent) -> ObserverControl {
        ObserverControl::Continue
    }

    /// Called immediately after an instruction completes.
    #[inline]
    fn on_instruction_post(&mut self, _evt: &InstructionPostEvent) -> ObserverControl {
        ObserverControl::Continue
    }

    /// Called for memory accesses when `WANTS_MEMORY == true`.
    #[inline]
    fn on_memory_access(&mut self, _evt: &MemoryAccessEvent) -> ObserverControl {
        ObserverControl::Continue
    }

    /// Called for I/O port accesses when `WANTS_IO == true`.
    #[inline]
    fn on_io_access(&mut self, _evt: &IoAccessEvent) -> ObserverControl {
        ObserverControl::Continue
    }

    /// Called when an IRQ line is asserted on the PIC (`WANTS_INTERRUPT == true`).
    #[inline]
    fn on_irq_raised(&mut self, _evt: &IrqEvent) -> ObserverControl {
        ObserverControl::Continue
    }

    /// Called when the CPU acknowledges and dispatches a hardware IRQ (`WANTS_INTERRUPT == true`).
    #[inline]
    fn on_irq_delivered(&mut self, _evt: &IrqDeliveredEvent) -> ObserverControl {
        ObserverControl::Continue
    }

    /// Called when `INT imm8`, `INT 3`, or `INTO` is executed (`WANTS_INTERRUPT == true`).
    #[inline]
    fn on_software_int(&mut self, _evt: &SoftwareIntEvent) -> ObserverControl {
        ObserverControl::Continue
    }

    /// Called for each DMA byte transfer (`WANTS_DMA == true`).
    #[inline]
    fn on_dma_transfer(&mut self, _evt: &DmaTransferEvent) -> ObserverControl {
        ObserverControl::Continue
    }

    /// Called when the CPU fast-forwards `skip_cycles` while halted (`WANTS_INSTRUCTION == true`).
    #[inline]
    fn on_hlt_skip(&mut self, _skip_cycles: u64) {}
}

/// Zero-cost observer used for normal end-user execution.
/// All capability flags are `false`, so every observer branch is constant-folded away.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopObserver;

impl ExecutionObserver for NoopObserver {
    const WANTS_INSTRUCTION: bool = false;
    const WANTS_MEMORY: bool = false;
    const WANTS_IO: bool = false;
    const WANTS_INTERRUPT: bool = false;
    const WANTS_DMA: bool = false;
}

/// Computes the `DataBus` observation bitmask from an `ExecutionObserver`'s compile-time flags.
#[inline]
pub(crate) const fn observer_bus_mask<O: ExecutionObserver + ?Sized>() -> u8 {
    (if O::WANTS_MEMORY { OBS_MEM } else { 0 })
        | (if O::WANTS_IO { OBS_IO } else { 0 })
        | (if O::WANTS_INTERRUPT { OBS_INT } else { 0 })
        | (if O::WANTS_DMA { OBS_DMA } else { 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CustomMaskObserver;
    impl ExecutionObserver for CustomMaskObserver {
        const WANTS_INSTRUCTION: bool = false;
        const WANTS_MEMORY: bool = true;
        const WANTS_IO: bool = true;
        const WANTS_INTERRUPT: bool = false;
        const WANTS_DMA: bool = true;
    }

    #[test]
    fn noop_observer_has_zero_bus_mask() {
        assert_eq!(observer_bus_mask::<NoopObserver>(), 0);
        assert_eq!(
            observer_bus_mask::<CustomMaskObserver>(),
            OBS_MEM | OBS_IO | OBS_DMA
        );
    }
}
