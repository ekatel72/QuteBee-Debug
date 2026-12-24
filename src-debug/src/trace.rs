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
    exec: TraceRing<TraceExecEntry>,
    io: TraceRing<TraceIoEntry>,
    int: TraceRing<TraceIntEntry>,
    dma: TraceRing<TraceDmaEntry>,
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
        self.exec.trim(capacity);
        self.io.trim(capacity);
        self.int.trim(capacity);
        self.dma.trim(capacity);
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
    }

    pub fn stats(&self) -> TraceStats {
        TraceStats {
            flags: self.flags,
            capacity: self.capacity,
            exec_len: self.exec.len(),
            io_len: self.io.len(),
            int_len: self.int.len(),
            dma_len: self.dma.len(),
            dropped_exec: self.exec.dropped(),
            dropped_io: self.io.dropped(),
            dropped_int: self.int.dropped(),
            dropped_dma: self.dma.dropped(),
        }
    }

    #[inline]
    pub fn record_exec(&mut self, evt: &InstructionPostEvent) {
        if !self.wants_exec() {
            return;
        }
        self.exec.push(
            self.capacity,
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
        self.io.push(
            self.capacity,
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
        self.int.push(
            self.capacity,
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
        self.int.push(
            self.capacity,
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
        self.int.push(
            self.capacity,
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
        self.dma.push(
            self.capacity,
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
        self.exec.drain(max_items)
    }

    pub fn drain_io(&mut self, max_items: usize) -> Vec<TraceIoEntry> {
        self.io.drain(max_items)
    }

    pub fn drain_int(&mut self, max_items: usize) -> Vec<TraceIntEntry> {
        self.int.drain(max_items)
    }

    pub fn drain_dma(&mut self, max_items: usize) -> Vec<TraceDmaEntry> {
        self.dma.drain(max_items)
    }
}

#[derive(Debug)]
struct TraceRing<T> {
    buf: VecDeque<T>,
    dropped: u64,
}

impl<T> TraceRing<T> {
    #[inline]
    fn push(&mut self, capacity: usize, item: T) {
        if capacity == 0 {
            return;
        }
        if self.buf.len() >= capacity {
            self.buf.pop_front();
            self.dropped = self.dropped.saturating_add(1);
        }
        self.buf.push_back(item);
    }

    fn trim(&mut self, capacity: usize) {
        while self.buf.len() > capacity {
            self.buf.pop_front();
        }
    }

    fn clear(&mut self) {
        self.buf.clear();
        self.dropped = 0;
    }

    fn drain(&mut self, max_items: usize) -> Vec<T> {
        let n = max_items.min(self.buf.len());
        self.buf.drain(..n).collect()
    }

    #[inline]
    fn len(&self) -> usize {
        self.buf.len()
    }

    #[inline]
    fn dropped(&self) -> u64 {
        self.dropped
    }
}

impl<T> Default for TraceRing<T> {
    fn default() -> Self {
        Self {
            buf: VecDeque::new(),
            dropped: 0,
        }
    }
}
