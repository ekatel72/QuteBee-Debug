// SPDX-License-Identifier: GPL-2.0-or-later

//! Shared binary wire constants and validated conversions between external FFI/IPC
//! representations and `qutebee-debug` / `qutebee-core` domain types.

use crate::breakpoints::{Breakpoint, BreakpointKind, IoTargetFilter, ACCESS_READ, ACCESS_WRITE};
use crate::memory_search::MAX_PHYS_ADDR_END;
use qutebee_core::emu_api::{
    DiskActivityKind, FrameCaptureOptions, ResetKind, RunOptions, StopReason,
};

// --- ResetKind ---
pub const RESET_SOFT: u32 = 0;
pub const RESET_HARD: u32 = 1;

// --- FrameCaptureOptions bitmask flags ---
pub const CAP_NONE: u32 = 0;
pub const CAP_SKIP_RENDER: u32 = 1 << 0;
pub const CAP_TVRAM: u32 = 1 << 1;
pub const CAP_PALETTE: u32 = 1 << 2;
pub const CAP_SNAPSHOT: u32 = 1 << 3;
pub const CAP_TEXT_UTF8: u32 = 1 << 4;
pub const CAP_KNOWN_MASK: u32 =
    CAP_SKIP_RENDER | CAP_TVRAM | CAP_PALETTE | CAP_SNAPSHOT | CAP_TEXT_UTF8;

// --- StopReason ---
pub const STOP_FRAME_COMPLETE: u32 = 0;
pub const STOP_CYCLE_BUDGET: u32 = 1;
pub const STOP_STEP_COMPLETE: u32 = 2;
pub const STOP_OBSERVER_BREAK: u32 = 3;
pub const STOP_CPU_HALTED: u32 = 4;
pub const STOP_CPU_RESET: u32 = 5;

// --- DiskActivityKind ---
pub const DISK_ACTIVITY_IDLE: u8 = 0;
pub const DISK_ACTIVITY_READ: u8 = 1;
pub const DISK_ACTIVITY_WRITE: u8 = 2;

// --- RunOptions bitmask flags ---
pub const RUN_NONE: u32 = 0;
pub const RUN_STOP_ON_HALT: u32 = 1 << 0;
pub const RUN_STOP_ON_CPU_RESET: u32 = 1 << 1;
pub const RUN_KNOWN_MASK: u32 = RUN_STOP_ON_HALT | RUN_STOP_ON_CPU_RESET;

// --- Breakpoint / watchpoint ---
pub const BP_KIND_EXEC_CS_IP: u32 = 1;
pub const BP_KIND_EXEC_PHYS: u32 = 2;
pub const BP_KIND_MEMORY: u32 = 3;
pub const BP_KIND_IO: u32 = 4;
pub const BP_KIND_SOFT_INT: u32 = 5;
pub const BP_KIND_IRQ: u32 = 6;

pub const IO_TARGET_ANY: u8 = 0;
pub const IO_TARGET_ONBOARD: u8 = 1;
pub const IO_TARGET_CBUS_ANY: u8 = 2;
pub const IO_TARGET_CBUS_SLOT: u8 = 3;
pub const IO_TARGET_UNMAPPED: u8 = 4;

pub const ACCESS_KNOWN_MASK: u8 = ACCESS_READ | ACCESS_WRITE;
pub const INT_FILTER_AH: u8 = 1 << 0;
pub const INT_FILTER_AX: u8 = 1 << 1;
pub const INT_FILTER_KNOWN_MASK: u8 = INT_FILTER_AH | INT_FILTER_AX;

pub const IRQ_TRIGGER_RAISED: u8 = 1 << 0;
pub const IRQ_TRIGGER_DELIVERED: u8 = 1 << 1;
pub const IRQ_TRIGGER_KNOWN_MASK: u8 = IRQ_TRIGGER_RAISED | IRQ_TRIGGER_DELIVERED;

/// Transport-neutral flat field representation of a breakpoint specification,
/// shared by `qutebee-ffi::QbBreakpointSpec` and `ipc_protocol` binary codecs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WireBreakpointFields {
    pub kind: u32,
    pub access_mask: u8,
    pub temporary: bool,
    pub enabled: bool,
    pub flags: u8,
    pub ignore_count: u32,
    pub addr_start: u32,
    pub addr_end: u32,
    pub seg_or_port_start: u16,
    pub off_or_port_end: u16,
    pub int_ax: u16,
    pub int_or_irq: u8,
    pub int_ah_or_slot: u8,
}

impl WireBreakpointFields {
    /// Converts a registered `Breakpoint` into its flat wire fields.
    pub fn from_debug(bp: Breakpoint) -> Self {
        let mut out = Self {
            temporary: bp.temporary,
            enabled: bp.enabled,
            ignore_count: bp.ignore_count,
            ..Self::default()
        };
        match bp.kind {
            BreakpointKind::ExecCsIp { cs, ip } => {
                out.kind = BP_KIND_EXEC_CS_IP;
                out.seg_or_port_start = cs;
                out.off_or_port_end = ip;
            }
            BreakpointKind::ExecPhys { phys_pc } => {
                out.kind = BP_KIND_EXEC_PHYS;
                out.addr_start = phys_pc;
            }
            BreakpointKind::Memory {
                start_phys,
                end_phys,
                access_mask,
                include_fetch,
            } => {
                out.kind = BP_KIND_MEMORY;
                out.addr_start = start_phys;
                out.addr_end = end_phys;
                out.access_mask = access_mask;
                out.flags = u8::from(include_fetch);
            }
            BreakpointKind::Io {
                port_start,
                port_end,
                access_mask,
                target,
            } => {
                out.kind = BP_KIND_IO;
                out.seg_or_port_start = port_start;
                out.off_or_port_end = port_end;
                out.access_mask = access_mask;
                match target {
                    IoTargetFilter::Any => out.flags = IO_TARGET_ANY,
                    IoTargetFilter::Onboard => out.flags = IO_TARGET_ONBOARD,
                    IoTargetFilter::CbusAny => out.flags = IO_TARGET_CBUS_ANY,
                    IoTargetFilter::CbusSlot(slot) => {
                        out.flags = IO_TARGET_CBUS_SLOT;
                        out.int_ah_or_slot = slot;
                    }
                    IoTargetFilter::Unmapped => out.flags = IO_TARGET_UNMAPPED,
                }
            }
            BreakpointKind::SoftInt { int_num, ah, ax } => {
                out.kind = BP_KIND_SOFT_INT;
                out.int_or_irq = int_num;
                if let Some(v) = ah {
                    out.flags |= INT_FILTER_AH;
                    out.int_ah_or_slot = v;
                }
                if let Some(v) = ax {
                    out.flags |= INT_FILTER_AX;
                    out.int_ax = v;
                }
            }
            BreakpointKind::Irq {
                irq,
                on_raised,
                on_delivered,
            } => {
                out.kind = BP_KIND_IRQ;
                out.int_or_irq = irq;
                if on_raised {
                    out.flags |= IRQ_TRIGGER_RAISED;
                }
                if on_delivered {
                    out.flags |= IRQ_TRIGGER_DELIVERED;
                }
            }
        }
        out
    }

    /// Validates wire fields and converts them into a `BreakpointKind`.
    pub fn to_debug_kind(self) -> Result<BreakpointKind, String> {
        match self.kind {
            BP_KIND_EXEC_CS_IP => {
                if self.access_mask != 0 || self.flags != 0 {
                    return Err(format!(
                        "ExecCsIp breakpoint does not accept access_mask/flags (access_mask=0x{:02X}, flags=0x{:02X})",
                        self.access_mask, self.flags
                    ));
                }
                Ok(BreakpointKind::ExecCsIp {
                    cs: self.seg_or_port_start,
                    ip: self.off_or_port_end,
                })
            }
            BP_KIND_EXEC_PHYS => {
                if self.access_mask != 0 || self.flags != 0 {
                    return Err(format!(
                        "ExecPhys breakpoint does not accept access_mask/flags (access_mask=0x{:02X}, flags=0x{:02X})",
                        self.access_mask, self.flags
                    ));
                }
                if self.addr_start >= MAX_PHYS_ADDR_END {
                    return Err(format!(
                        "phys_pc out of 24-bit range: 0x{:08X}",
                        self.addr_start
                    ));
                }
                Ok(BreakpointKind::ExecPhys {
                    phys_pc: self.addr_start,
                })
            }
            BP_KIND_MEMORY => {
                if self.addr_start > self.addr_end || self.addr_end >= MAX_PHYS_ADDR_END {
                    return Err(format!(
                        "Invalid memory watchpoint range [0x{:06X}..=0x{:06X}]",
                        self.addr_start, self.addr_end
                    ));
                }
                let unknown_access = self.access_mask & !ACCESS_KNOWN_MASK;
                if unknown_access != 0 {
                    return Err(format!(
                        "Unknown memory watchpoint access_mask bits set: 0x{unknown_access:02X}"
                    ));
                }
                let mask = self.access_mask & ACCESS_KNOWN_MASK;
                if mask == 0 {
                    return Err(
                        "Memory watchpoint access_mask must include READ or WRITE".to_string()
                    );
                }
                if self.flags > 1 {
                    return Err(format!(
                        "Invalid memory watchpoint flags: 0x{:02X} (expected 0 or 1)",
                        self.flags
                    ));
                }
                Ok(BreakpointKind::Memory {
                    start_phys: self.addr_start,
                    end_phys: self.addr_end,
                    access_mask: mask,
                    include_fetch: self.flags != 0,
                })
            }
            BP_KIND_IO => {
                if self.seg_or_port_start > self.off_or_port_end {
                    return Err(format!(
                        "Invalid I/O port range [0x{:04X}..=0x{:04X}]",
                        self.seg_or_port_start, self.off_or_port_end
                    ));
                }
                let unknown_access = self.access_mask & !ACCESS_KNOWN_MASK;
                if unknown_access != 0 {
                    return Err(format!(
                        "Unknown I/O breakpoint access_mask bits set: 0x{unknown_access:02X}"
                    ));
                }
                let mask = self.access_mask & ACCESS_KNOWN_MASK;
                if mask == 0 {
                    return Err("I/O breakpoint access_mask must include READ or WRITE".to_string());
                }
                let target = match self.flags {
                    IO_TARGET_ANY => IoTargetFilter::Any,
                    IO_TARGET_ONBOARD => IoTargetFilter::Onboard,
                    IO_TARGET_CBUS_ANY => IoTargetFilter::CbusAny,
                    IO_TARGET_CBUS_SLOT => {
                        if self.int_ah_or_slot >= 8 {
                            return Err(format!(
                                "Invalid C-Bus slot: {} (expected 0..=7)",
                                self.int_ah_or_slot
                            ));
                        }
                        IoTargetFilter::CbusSlot(self.int_ah_or_slot)
                    }
                    IO_TARGET_UNMAPPED => IoTargetFilter::Unmapped,
                    other => return Err(format!("Invalid I/O target filter: {other}")),
                };
                Ok(BreakpointKind::Io {
                    port_start: self.seg_or_port_start,
                    port_end: self.off_or_port_end,
                    access_mask: mask,
                    target,
                })
            }
            BP_KIND_SOFT_INT => {
                if self.access_mask != 0 {
                    return Err(format!(
                        "SoftInt breakpoint does not accept access_mask: 0x{:02X}",
                        self.access_mask
                    ));
                }
                let unknown_flags = self.flags & !INT_FILTER_KNOWN_MASK;
                if unknown_flags != 0 {
                    return Err(format!(
                        "Unknown SoftInt filter flags bits set: 0x{unknown_flags:02X}"
                    ));
                }
                Ok(BreakpointKind::SoftInt {
                    int_num: self.int_or_irq,
                    ah: ((self.flags & INT_FILTER_AH) != 0).then_some(self.int_ah_or_slot),
                    ax: ((self.flags & INT_FILTER_AX) != 0).then_some(self.int_ax),
                })
            }
            BP_KIND_IRQ => {
                if self.access_mask != 0 {
                    return Err(format!(
                        "IRQ breakpoint does not accept access_mask: 0x{:02X}",
                        self.access_mask
                    ));
                }
                if self.int_or_irq > 15 && self.int_or_irq != 0xFF {
                    return Err(format!(
                        "Invalid IRQ number: {} (expected 0..=15 or 0xFF)",
                        self.int_or_irq
                    ));
                }
                let unknown_flags = self.flags & !IRQ_TRIGGER_KNOWN_MASK;
                if unknown_flags != 0 {
                    return Err(format!(
                        "Unknown IRQ trigger flags bits set: 0x{unknown_flags:02X}"
                    ));
                }
                let trig = if self.flags == 0 {
                    IRQ_TRIGGER_DELIVERED
                } else {
                    self.flags
                };
                Ok(BreakpointKind::Irq {
                    irq: self.int_or_irq,
                    on_raised: (trig & IRQ_TRIGGER_RAISED) != 0,
                    on_delivered: (trig & IRQ_TRIGGER_DELIVERED) != 0,
                })
            }
            other => Err(format!("Unknown breakpoint kind: {other}")),
        }
    }
}

/// Converts `StopReason` into the wire `(stop_reason_u32, break_id_u32)` pair.
pub const fn stop_reason_to_wire(reason: StopReason) -> (u32, u32) {
    match reason {
        StopReason::FrameComplete => (STOP_FRAME_COMPLETE, 0),
        StopReason::CycleBudget => (STOP_CYCLE_BUDGET, 0),
        StopReason::StepComplete => (STOP_STEP_COMPLETE, 0),
        StopReason::ObserverBreak(id) => (STOP_OBSERVER_BREAK, id),
        StopReason::CpuHalted => (STOP_CPU_HALTED, 0),
        StopReason::CpuReset => (STOP_CPU_RESET, 0),
    }
}

/// Converts `DiskActivityKind` into its wire `u8` representation.
pub const fn disk_activity_to_wire(kind: DiskActivityKind) -> u8 {
    match kind {
        DiskActivityKind::Idle => DISK_ACTIVITY_IDLE,
        DiskActivityKind::Read => DISK_ACTIVITY_READ,
        DiskActivityKind::Write => DISK_ACTIVITY_WRITE,
    }
}

/// Decodes and validates wire `capture_flags` into `FrameCaptureOptions`.
pub fn capture_flags_from_wire(flags: u32) -> Result<FrameCaptureOptions, String> {
    let unknown = flags & !CAP_KNOWN_MASK;
    if unknown != 0 {
        return Err(format!("Unknown capture_flags bits set: 0x{unknown:08X}"));
    }
    Ok(FrameCaptureOptions {
        skip_render: (flags & CAP_SKIP_RENDER) != 0,
        include_tvram: (flags & CAP_TVRAM) != 0,
        include_palette: (flags & CAP_PALETTE) != 0,
        include_snapshot: (flags & CAP_SNAPSHOT) != 0,
        include_text_utf8: (flags & CAP_TEXT_UTF8) != 0,
    })
}

/// Decodes and validates wire `run_flags` into `RunOptions`.
pub fn run_flags_from_wire(flags: u32) -> Result<RunOptions, String> {
    let unknown = flags & !RUN_KNOWN_MASK;
    if unknown != 0 {
        return Err(format!("Unknown run_flags bits set: 0x{unknown:08X}"));
    }
    Ok(RunOptions {
        stop_on_halt: (flags & RUN_STOP_ON_HALT) != 0,
        stop_on_cpu_reset: (flags & RUN_STOP_ON_CPU_RESET) != 0,
    })
}

/// Decodes and validates wire `reset_kind` into `ResetKind`.
pub fn reset_kind_from_wire(kind: u32) -> Result<ResetKind, String> {
    match kind {
        RESET_SOFT => Ok(ResetKind::Soft),
        RESET_HARD => Ok(ResetKind::Hard),
        other => Err(format!(
            "Invalid reset_kind: {other} (expected Soft=0 or Hard=1)"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_breakpoint_rejects_unknown_flags_and_access_mask_bits() {
        // IRQ: unknown bit 0x04 must error instead of creating a dead breakpoint
        let bad_irq = WireBreakpointFields {
            kind: BP_KIND_IRQ,
            int_or_irq: 1,
            flags: 0x04,
            ..Default::default()
        };
        assert!(bad_irq.to_debug_kind().is_err());

        // IRQ: default flags=0 maps to delivered=true
        let ok_irq = WireBreakpointFields {
            kind: BP_KIND_IRQ,
            int_or_irq: 1,
            flags: 0,
            ..Default::default()
        };
        assert_eq!(
            ok_irq.to_debug_kind().unwrap(),
            BreakpointKind::Irq {
                irq: 1,
                on_raised: false,
                on_delivered: true,
            }
        );

        // SoftInt: unknown bit 0x04 must error
        let bad_int = WireBreakpointFields {
            kind: BP_KIND_SOFT_INT,
            int_or_irq: 0x21,
            flags: 0x04,
            ..Default::default()
        };
        assert!(bad_int.to_debug_kind().is_err());

        // Memory: unknown access_mask bit 0x04 or flags > 1 must error
        let bad_mem_access = WireBreakpointFields {
            kind: BP_KIND_MEMORY,
            addr_start: 0x1000,
            addr_end: 0x1001,
            access_mask: ACCESS_WRITE | 0x04,
            ..Default::default()
        };
        assert!(bad_mem_access.to_debug_kind().is_err());

        let bad_mem_flags = WireBreakpointFields {
            kind: BP_KIND_MEMORY,
            addr_start: 0x1000,
            addr_end: 0x1001,
            access_mask: ACCESS_READ,
            flags: 2,
            ..Default::default()
        };
        assert!(bad_mem_flags.to_debug_kind().is_err());

        // IO: unknown access_mask bit 0x80 must error
        let bad_io = WireBreakpointFields {
            kind: BP_KIND_IO,
            seg_or_port_start: 0x60,
            off_or_port_end: 0x60,
            access_mask: ACCESS_READ | 0x80,
            ..Default::default()
        };
        assert!(bad_io.to_debug_kind().is_err());
    }
}
