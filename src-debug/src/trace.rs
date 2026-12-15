// SPDX-License-Identifier: GPL-2.0-or-later

use qutebee_core::emu_api::{
    DmaDirection, DmaTransferEvent, InstructionPostEvent, IoAccessEvent, IoTarget,
    IrqDeliveredEvent, IrqEvent, SoftwareIntEvent,
};
use std::collections::VecDeque;

/// Bitmask controlling which event categories `TraceRecorder` captures.
pub const TRACE_NONE: u32 = 0;
pub const TRACE_EXEC: u32 = 1 << 0;
pub const TRACE_IO: u32 = 1 << 1;
pub const TRACE_INT: u32 = 1 << 2;
pub const TRACE_DMA: u32 = 1 << 3;
pub const TRACE_ALL: u32 = TRACE_EXEC | TRACE_IO | TRACE_INT | TRACE_DMA;

/// Kind tag in `TraceIntEntry::kind`.
pub const TRACE_INT_SOFTWARE: u8 = 0;
pub const TRACE_INT_IRQ_RAISED: u8 = 1;
pub const TRACE_INT_IRQ_DELIVERED: u8 = 2;

/// Direction tag in `TraceDmaEntry::dir`.
pub const TRACE_DMA_VERIFY: u8 = 0;
pub const TRACE_DMA_WRITE_TO_MEM: u8 = 1;
pub const TRACE_DMA_READ_FROM_MEM: u8 = 2;

/// Target kind tag in `TraceIoEntry::target_kind`.
pub const TRACE_IO_TARGET_ONBOARD: u8 = 1;
pub const TRACE_IO_TARGET_CBUS: u8 = 3;
pub const TRACE_IO_TARGET_UNMAPPED: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TraceExecEntry {
    pub total_cycles: u64,
    pub phys_pc: u32,
    pub cs: u16,
    pub ip: u16,
    pub instr_cycles: u32,
    pub opcode: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TraceIoEntry {
    pub total_cycles: u64,
    pub port: u16,
    pub value: u16,
    pub width: u8,
    pub is_write: u8,
    pub target_kind: u8,
    pub cbus_slot: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TraceIntEntry {
    pub total_cycles: u64,
    pub cs: u16,
    pub ip: u16,
    pub ax: u16,
    pub int_num: u8,
    pub kind: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TraceDmaEntry {
    pub total_cycles: u64,
    pub phys_addr24: u32,
    pub ch: u8,
    pub byte_val: u8,
    pub dir: u8,
    pub is_tc: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TraceStats {
    pub flags: u32,
    pub capacity: usize,
    pub exec_len: usize,
    pub io_len: usize,
    pub int_len: usize,
    pub dma_len: usize,
    pub dropped_exec: u64,
    pub dropped_io: u64,
    pub dropped_int: u64,
    pub dropped_dma: u64,
}

/// Fixed-capacity ring-buffer execution trace recorder for instructions, I/O, INT/IRQ, and DMA.
#[derive(Debug, Default)]
pub struct TraceRecorder {
    flags: u32,
    capacity: usize,
    exec: VecDeque<TraceExecEntry>,
    io: VecDeque<TraceIoEntry>,
    int: VecDeque<TraceIntEntry>,
    dma: VecDeque<TraceDmaEntry>,
    dropped_exec: u64,
    dropped_io: u64,
    dropped_int: u64,
    dropped_dma: u64,
}

impl TraceRecorder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Configures enabled trace categories (`flags`) and per-category ring capacity.
    /// Setting `flags == 0` or `capacity == 0` disables tracing cleanly.
    pub fn configure(&mut self, flags: u32, capacity: usize) {
        self.flags = if capacity == 0 {
            TRACE_NONE
        } else {
            flags & TRACE_ALL
        };
        self.capacity = capacity;
        trim_ring(&mut self.exec, capacity);
        trim_ring(&mut self.io, capacity);
        trim_ring(&mut self.int, capacity);
        trim_ring(&mut self.dma, capacity);
    }

    #[inline]
    pub fn flags(&self) -> u32 {
        self.flags
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    #[inline]
    pub fn wants_exec(&self) -> bool {
        (self.flags & TRACE_EXEC) != 0 && self.capacity > 0
    }

    #[inline]
    pub fn wants_io(&self) -> bool {
        (self.flags & TRACE_IO) != 0 && self.capacity > 0
    }

    #[inline]
    pub fn wants_int(&self) -> bool {
        (self.flags & TRACE_INT) != 0 && self.capacity > 0
    }

    #[inline]
    pub fn wants_dma(&self) -> bool {
        (self.flags & TRACE_DMA) != 0 && self.capacity > 0
    }

    pub fn clear(&mut self) {
        self.exec.clear();
        self.io.clear();
        self.int.clear();
        self.dma.clear();
        self.dropped_exec = 0;
        self.dropped_io = 0;
        self.dropped_int = 0;
        self.dropped_dma = 0;
    }

    pub fn stats(&self) -> TraceStats {
        TraceStats {
            flags: self.flags,
            capacity: self.capacity,
            exec_len: self.exec.len(),
            io_len: self.io.len(),
            int_len: self.int.len(),
            dma_len: self.dma.len(),
            dropped_exec: self.dropped_exec,
            dropped_io: self.dropped_io,
            dropped_int: self.dropped_int,
            dropped_dma: self.dropped_dma,
        }
    }

    #[inline]
    pub fn record_exec(&mut self, evt: &InstructionPostEvent) {
        if !self.wants_exec() {
            return;
        }
        push_ring(
            &mut self.exec,
            self.capacity,
            &mut self.dropped_exec,
            TraceExecEntry {
                total_cycles: evt.total_cycles,
                phys_pc: evt.phys_pc,
                cs: evt.cs,
                ip: evt.ip,
                instr_cycles: evt.cycles.min(u32::MAX as u64) as u32,
                opcode: evt.opcode,
            },
        );
    }

    #[inline]
    pub fn record_io(&mut self, total_cycles: u64, evt: &IoAccessEvent) {
        if !self.wants_io() {
            return;
        }
        let (target_kind, cbus_slot) = match evt.target {
            IoTarget::Onboard => (TRACE_IO_TARGET_ONBOARD, 0xFF),
            IoTarget::Cbus(slot) => (TRACE_IO_TARGET_CBUS, slot),
            IoTarget::Unmapped => (TRACE_IO_TARGET_UNMAPPED, 0xFF),
        };
        push_ring(
            &mut self.io,
            self.capacity,
            &mut self.dropped_io,
            TraceIoEntry {
                total_cycles,
                port: evt.port,
                value: evt.value,
                width: evt.width,
                is_write: u8::from(evt.is_write),
                target_kind,
                cbus_slot,
            },
        );
    }

    #[inline]
    pub fn record_soft_int(&mut self, total_cycles: u64, evt: &SoftwareIntEvent) {
        if !self.wants_int() {
            return;
        }
        push_ring(
            &mut self.int,
            self.capacity,
            &mut self.dropped_int,
            TraceIntEntry {
                total_cycles,
                cs: evt.cs,
                ip: evt.ip,
                ax: evt.ax,
                int_num: evt.int_num,
                kind: TRACE_INT_SOFTWARE,
            },
        );
    }

    #[inline]
    pub fn record_irq_raised(&mut self, total_cycles: u64, evt: &IrqEvent) {
        if !self.wants_int() {
            return;
        }
        push_ring(
            &mut self.int,
            self.capacity,
            &mut self.dropped_int,
            TraceIntEntry {
                total_cycles,
                cs: 0,
                ip: 0,
                ax: 0,
                int_num: evt.irq,
                kind: TRACE_INT_IRQ_RAISED,
            },
        );
    }

    #[inline]
    pub fn record_irq_delivered(&mut self, total_cycles: u64, evt: &IrqDeliveredEvent) {
        if !self.wants_int() {
            return;
        }
        push_ring(
            &mut self.int,
            self.capacity,
            &mut self.dropped_int,
            TraceIntEntry {
                total_cycles,
                cs: 0,
                ip: 0,
                ax: u16::from(evt.vector),
                int_num: evt.irq,
                kind: TRACE_INT_IRQ_DELIVERED,
            },
        );
    }

    #[inline]
    pub fn record_dma(&mut self, total_cycles: u64, evt: &DmaTransferEvent) {
        if !self.wants_dma() {
            return;
        }
        let dir = match evt.dir {
            DmaDirection::Verify => TRACE_DMA_VERIFY,
            DmaDirection::WriteToMemory => TRACE_DMA_WRITE_TO_MEM,
            DmaDirection::ReadFromMemory => TRACE_DMA_READ_FROM_MEM,
        };
        push_ring(
            &mut self.dma,
            self.capacity,
            &mut self.dropped_dma,
            TraceDmaEntry {
                total_cycles,
                phys_addr24: evt.phys_addr24,
                ch: evt.ch,
                byte_val: evt.byte_val,
                dir,
                is_tc: u8::from(evt.is_tc),
            },
        );
    }

    pub fn drain_exec(&mut self, max_items: usize) -> Vec<TraceExecEntry> {
        let n = max_items.min(self.exec.len());
        self.exec.drain(..n).collect()
    }

    pub fn drain_io(&mut self, max_items: usize) -> Vec<TraceIoEntry> {
        let n = max_items.min(self.io.len());
        self.io.drain(..n).collect()
    }

    pub fn drain_int(&mut self, max_items: usize) -> Vec<TraceIntEntry> {
        let n = max_items.min(self.int.len());
        self.int.drain(..n).collect()
    }

    pub fn drain_dma(&mut self, max_items: usize) -> Vec<TraceDmaEntry> {
        let n = max_items.min(self.dma.len());
        self.dma.drain(..n).collect()
    }
}

#[inline]
fn push_ring<T>(ring: &mut VecDeque<T>, capacity: usize, dropped: &mut u64, item: T) {
    if capacity == 0 {
        return;
    }
    if ring.len() >= capacity {
        ring.pop_front();
        *dropped = dropped.saturating_add(1);
    }
    ring.push_back(item);
}

fn trim_ring<T>(ring: &mut VecDeque<T>, capacity: usize) {
    while ring.len() > capacity {
        ring.pop_front();
    }
}
