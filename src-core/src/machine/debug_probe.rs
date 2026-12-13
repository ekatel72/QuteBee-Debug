// SPDX-License-Identifier: GPL-2.0-or-later
//
// Live state snapshot + short-window profiler implemented as an `ExecutionObserver`.
// Available in both debug and release builds (used by F12 hotkey and diagnostic export).

use super::{
    cpu::{Cpu, REG_CS, REG_SP, REG_SS},
    data_bus::DataBus,
    observer::{
        ExecutionObserver, InstructionEvent, IoAccessEvent, IoTarget, ObserverControl,
        SoftwareIntEvent,
    },
    snapshot::{SystemSnapshot, SNAPSHOT_ABI_VERSION},
};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;

pub const PROFILE_FRAMES: u32 = 30;

const IRQ_NAMES: [&str; 16] = [
    "IRQ0  (PIT Timer)",
    "IRQ1  (Keyboard)",
    "IRQ2  (CRTV/VSYNC)",
    "IRQ3  (INT0/Ext)",
    "IRQ4  (RS-232C)",
    "IRQ5  (INT1/Ext)",
    "IRQ6  (INT2/Ext)",
    "IRQ7  (Slave Cascade)",
    "IRQ8  (Printer/INT3)",
    "IRQ9  (SASI HDD)",
    "IRQ10 (FDC 640KB)",
    "IRQ11 (FDC 1MB)",
    "IRQ12 (Sound86/OPNA)",
    "IRQ13 (Bus Mouse)",
    "IRQ14 (NDP/Ext)",
    "IRQ15 (Reserved)",
];

#[derive(Debug, Clone, Copy, Default)]
pub struct DebugIoStat {
    pub count: u64,
    pub first_val: u16,
    pub last_val: u16,
    pub target: IoTarget,
}

/// Single aggregated I/O port entry recorded during a diagnostic profiling window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagnosticIoEntry {
    pub port: u16,
    pub is_write: bool,
    pub count: u64,
    pub first_val: u16,
    pub last_val: u16,
    pub target: IoTarget,
}

/// Top executed `CS:IP` hotspot recorded during a diagnostic profiling window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagnosticHotspot {
    pub cs: u16,
    pub ip: u16,
    pub count: u64,
    pub bytes: [u8; 3],
}

/// Aggregated software interrupt (`INT imm8` + `AH`) entry recorded during a profiling window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagnosticSoftInt {
    pub int_num: u8,
    pub ah: u8,
    pub count: u64,
}

/// Structured execution / IRQ / I/O statistics collected over `window_frames` frames.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DiagnosticProfileSummary {
    pub window_frames: u32,
    pub total_cycles: u64,
    pub executed_instructions: u64,
    pub hlt_cycles: u64,
    pub hlt_loops: u64,
    pub irq_raised_delta: [u64; 16],
    pub irq_delivered_delta: [u64; 16],
    pub top_hotspots: Vec<DiagnosticHotspot>,
    pub top_io: Vec<DiagnosticIoEntry>,
    pub unmapped_io: Vec<DiagnosticIoEntry>,
    pub top_soft_ints: Vec<DiagnosticSoftInt>,
}

/// Host-clock-free structured diagnostic capture produced by `src-core`.
#[derive(Debug, Clone)]
pub struct DiagnosticCapture {
    pub abi_version: u32,
    pub snapshot: SystemSnapshot,
    pub devices_summary: String,
    pub text_screen_utf8: String,
    pub text_screen_all_lines: Vec<String>,
    pub profile: Option<DiagnosticProfileSummary>,
}

pub struct DebugProbe {
    active: bool,
    write_to_file: bool,
    target_frames: u32,
    remaining_frames: u32,
    snapshot_seq: u32,
    start_cycles: u64,
    start_irq_raised: [u64; 16],
    start_irq_delivered: [u64; 16],
    exec_instructions: u64,
    hlt_cycles: u64,
    hlt_loops: u64,
    pc_counts: HashMap<(u16, u16), u64>,
    int_counts: HashMap<(u8, u8), u64>,
    io_stats: HashMap<(u16, bool), DebugIoStat>,
    initial_report: String,
    last_report: Option<String>,
    last_capture: Option<DiagnosticCapture>,
}

impl Default for DebugProbe {
    fn default() -> Self {
        Self::new()
    }
}

impl ExecutionObserver for DebugProbe {
    const WANTS_INSTRUCTION: bool = true;
    const WANTS_MEMORY: bool = false;
    const WANTS_IO: bool = true;
    const WANTS_INTERRUPT: bool = true;
    const WANTS_DMA: bool = false;

    #[inline]
    fn on_instruction_pre(&mut self, evt: &InstructionEvent) -> ObserverControl {
        self.exec_instructions += 1;
        *self.pc_counts.entry((evt.cs, evt.ip)).or_insert(0) += 1;
        ObserverControl::Continue
    }

    #[inline]
    fn on_io_access(&mut self, evt: &IoAccessEvent) -> ObserverControl {
        self.io_stats
            .entry((evt.port, evt.is_write))
            .and_modify(|st| {
                st.count += 1;
                st.last_val = evt.value;
            })
            .or_insert(DebugIoStat {
                count: 1,
                first_val: evt.value,
                last_val: evt.value,
                target: evt.target,
            });
        ObserverControl::Continue
    }

    #[inline]
    fn on_software_int(&mut self, evt: &SoftwareIntEvent) -> ObserverControl {
        let ah = (evt.ax >> 8) as u8;
        *self.int_counts.entry((evt.int_num, ah)).or_insert(0) += 1;
        ObserverControl::Continue
    }

    #[inline]
    fn on_hlt_skip(&mut self, skip_cycles: u64) {
        self.hlt_cycles += skip_cycles;
        self.hlt_loops += 1;
    }
}

impl DebugProbe {
    pub fn new() -> Self {
        Self {
            active: false,
            write_to_file: false,
            target_frames: PROFILE_FRAMES,
            remaining_frames: 0,
            snapshot_seq: 0,
            start_cycles: 0,
            start_irq_raised: [0; 16],
            start_irq_delivered: [0; 16],
            exec_instructions: 0,
            hlt_cycles: 0,
            hlt_loops: 0,
            pc_counts: HashMap::new(),
            int_counts: HashMap::new(),
            io_stats: HashMap::new(),
            initial_report: String::new(),
            last_report: None,
            last_capture: None,
        }
    }

    #[inline]
    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn take_last_report(&mut self) -> Option<String> {
        self.last_report.take()
    }

    pub fn take_last_capture(&mut self) -> Option<DiagnosticCapture> {
        self.last_capture.take()
    }

    pub fn cancel(&mut self) {
        if self.active {
            self.active = false;
            self.remaining_frames = 0;
            self.pc_counts.clear();
            self.int_counts.clear();
            self.io_stats.clear();
            self.initial_report.clear();
            self.last_capture = None;
        }
    }

    pub fn start(&mut self, cpu: &Cpu, bus: &DataBus, frames: u32, write_to_file: bool) {
        let window = frames.max(1);
        self.snapshot_seq += 1;
        self.active = true;
        self.write_to_file = write_to_file;
        self.target_frames = window;
        self.remaining_frames = window;
        self.start_cycles = cpu.cycles();
        let (raised, delivered) = bus.pic_irq_counts();
        self.start_irq_raised = raised;
        self.start_irq_delivered = delivered;
        self.exec_instructions = 0;
        self.hlt_cycles = 0;
        self.hlt_loops = 0;
        self.pc_counts.clear();
        self.int_counts.clear();
        self.io_stats.clear();
        self.initial_report.clear();
        self.last_capture = None;

        let out = &mut self.initial_report;
        let _ = writeln!(
            out,
            "================================================================================"
        );
        let _ = writeln!(
            out,
            " QuteBee Debug Snapshot #{:03} (window = {} frames)",
            self.snapshot_seq, window
        );
        let _ = writeln!(
            out,
            "================================================================================\n"
        );

        let _ = writeln!(out, "## 1. Instant CPU Snapshot");
        let _ = writeln!(out, "{}\n", cpu.debug_snapshot());

        let cs = cpu.seg_regs(REG_CS);
        let ip = cpu.ip();
        let _ = writeln!(
            out,
            "### Code bytes around current CS:IP ({:04X}:{:04X})",
            cs, ip
        );
        dump_code_window(out, bus, cs, ip, 16, 48);
        let _ = writeln!(out);

        let ss = cpu.seg_regs(REG_SS);
        let sp = cpu.reg16(REG_SP);
        let _ = writeln!(
            out,
            "### Stack dump (SS:SP = {:04X}:{:04X}, 32 words)",
            ss, sp
        );
        for row in 0..4u16 {
            let off = sp.wrapping_add(row * 16);
            let _ = write!(out, "  {:04X}:{:04X} :", ss, off);
            for col in 0..8u16 {
                let w = bus.peek_segment_u16(ss, off.wrapping_add(col * 2));
                let _ = write!(out, " {:04X}", w);
            }
            let _ = writeln!(out);
        }
        let _ = writeln!(out);

        let _ = writeln!(out, "## 2. Interrupt Vector Table (IVT: INT 08h..1Fh, 21h)");
        let ivt_list: &[u8] = &[
            0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15,
            0x16, 0x17, 0x18, 0x19, 0x1A, 0x1B, 0x1C, 0x1D, 0x1E, 0x1F, 0x21,
        ];
        for &vec in ivt_list {
            let base = (vec as u16) * 4;
            let off = bus.peek_segment_u16(0x0000, base);
            let seg = bus.peek_segment_u16(0x0000, base + 2);
            let label = match vec {
                0x08 => "IRQ0  PIT",
                0x09 => "IRQ1  KBD",
                0x0A => "IRQ2  VSYNC",
                0x0B => "IRQ3  INT0",
                0x0C => "IRQ4  RS232C",
                0x0D => "IRQ5  INT1",
                0x0E => "IRQ6  INT2",
                0x0F => "IRQ7  Slave",
                0x10 => "IRQ8  PRN/INT3",
                0x11 => "IRQ9  SASI",
                0x12 => "IRQ10 FDC 640K",
                0x13 => "IRQ11 FDC 1M",
                0x14 => "IRQ12 Sound86",
                0x15 => "IRQ13 Mouse",
                0x16 => "IRQ14 NDP",
                0x17 => "IRQ15 Reserved",
                0x18 => "BIOS  CRT/KBD",
                0x19 => "BIOS  RS232C",
                0x1A => "BIOS  PRN",
                0x1B => "BIOS  DISK",
                0x1C => "BIOS  TIMER/RTC",
                0x1D => "BIOS  EXT",
                0x1E => "BIOS  EXT",
                0x1F => "BIOS  EXT/98",
                0x21 => "DOS   INT21",
                _ => "",
            };
            let _ = writeln!(
                out,
                "  INT {:02X}h ({:<15}) -> {:04X}:{:04X}",
                vec, label, seg, off
            );
        }
        let _ = writeln!(out);

        let _ = writeln!(out, "## 3. PC-98 BIOS Work Area (0000:0500..056F)");
        for row in 0..7u16 {
            let off = 0x0500 + row * 16;
            let _ = write!(out, "  0000:{:04X} :", off);
            for col in 0..16u16 {
                let b = bus.peek_segment_u8(0x0000, off + col);
                let _ = write!(out, " {:02X}", b);
            }
            let _ = writeln!(out);
        }
        let _ = writeln!(out);

        let _ = writeln!(out, "## 4. Peripheral Devices State (at start)");
        let _ = writeln!(out, "{}", bus.debug_devices_summary());

        log::info!(
            "[PROBE] Snapshot #{:03} started: profiling next {} frames...",
            self.snapshot_seq,
            window
        );
    }

    pub fn on_frame_end(&mut self, cpu: &Cpu, bus: &DataBus, snapshot: SystemSnapshot) {
        if !self.active {
            return;
        }
        self.remaining_frames = self.remaining_frames.saturating_sub(1);
        if self.remaining_frames > 0 {
            return;
        }

        self.active = false;
        let window = self.target_frames;
        let io_stats = std::mem::take(&mut self.io_stats);
        let (end_raised, end_delivered) = bus.pic_irq_counts();
        let total_cycles = cpu.cycles().saturating_sub(self.start_cycles);
        let hlt_pct = if total_cycles > 0 {
            (self.hlt_cycles as f64 / total_cycles as f64) * 100.0
        } else {
            0.0
        };

        let mut report = std::mem::take(&mut self.initial_report);

        let _ = writeln!(
            report,
            "## 5. Execution Summary ({} frames, {} cycles)",
            window, total_cycles
        );
        let _ = writeln!(
            report,
            "  executed_instructions : {}",
            self.exec_instructions
        );
        let _ = writeln!(
            report,
            "  hlt_cycles            : {} ({:.1}%, {} ticks)",
            self.hlt_cycles, hlt_pct, self.hlt_loops
        );
        let _ = writeln!(
            report,
            "  CPU state at end      : {}\n",
            cpu.debug_snapshot()
        );

        let mut irq_raised_delta = [0u64; 16];
        let mut irq_delivered_delta = [0u64; 16];
        let _ = writeln!(report, "## 6. IRQ Activity Delta ({} frames)", window);
        let _ = writeln!(
            report,
            "  {:<24} | {:>10} | {:>10}",
            "IRQ", "raised", "delivered"
        );
        let _ = writeln!(report, "  {:-<24}-+-{:-<10}-+-{:-<10}", "", "", "");
        for i in 0..16 {
            let dr = end_raised[i].saturating_sub(self.start_irq_raised[i]);
            let dd = end_delivered[i].saturating_sub(self.start_irq_delivered[i]);
            irq_raised_delta[i] = dr;
            irq_delivered_delta[i] = dd;
            let _ = writeln!(report, "  {:<24} | {:>10} | {:>10}", IRQ_NAMES[i], dr, dd);
        }
        let _ = writeln!(report);

        let mut pcs: Vec<((u16, u16), u64)> = self.pc_counts.drain().collect();
        pcs.sort_by_key(|a| std::cmp::Reverse(a.1));
        let mut top_hotspots = Vec::with_capacity(pcs.len().min(20));
        let _ = writeln!(report, "## 7. Top 20 Hotspot CS:IP");
        for (rank, &((cs, ip), count)) in pcs.iter().take(20).enumerate() {
            let pct = if self.exec_instructions > 0 {
                (count as f64 / self.exec_instructions as f64) * 100.0
            } else {
                0.0
            };
            let op = bus.peek_segment_u8(cs, ip);
            let op1 = bus.peek_segment_u8(cs, ip.wrapping_add(1));
            let op2 = bus.peek_segment_u8(cs, ip.wrapping_add(2));
            top_hotspots.push(DiagnosticHotspot {
                cs,
                ip,
                count,
                bytes: [op, op1, op2],
            });
            let _ = writeln!(
                report,
                "  #{:02} {:04X}:{:04X}  count={:>9} ({:>5.1}%)  bytes=[{:02X} {:02X} {:02X}]",
                rank + 1,
                cs,
                ip,
                count,
                pct,
                op,
                op1,
                op2
            );
        }
        let _ = writeln!(report);

        let _ = writeln!(
            report,
            "### Code Windows Around Distinct Top Hotspots (32B before .. 32B after)"
        );
        let mut dumped_centers: Vec<u32> = Vec::new();
        for &((cs, ip), count) in &pcs {
            let phys = ((cs as u32) << 4) + (ip as u32);
            if dumped_centers.iter().any(|&c| c.abs_diff(phys) < 48) {
                continue;
            }
            let _ = writeln!(report, "  [Hotspot {:04X}:{:04X}, count={}]", cs, ip, count);
            dump_code_window(&mut report, bus, cs, ip, 32, 32);
            let _ = writeln!(report);
            dumped_centers.push(phys);
            if dumped_centers.len() >= 3 {
                break;
            }
        }

        let mut ios: Vec<((u16, bool), DebugIoStat)> = io_stats.into_iter().collect();
        ios.sort_by_key(|a| std::cmp::Reverse(a.1.count));
        let top_io: Vec<DiagnosticIoEntry> = ios
            .iter()
            .take(25)
            .map(|&((port, is_write), st)| DiagnosticIoEntry {
                port,
                is_write,
                count: st.count,
                first_val: st.first_val,
                last_val: st.last_val,
                target: st.target,
            })
            .collect();
        let _ = writeln!(report, "## 8. Top 25 I/O Port Accesses");
        let _ = writeln!(
            report,
            "  {:>6} | {:>3} | {:>10} | {:>9} | {:>8} | Status",
            "Port", "Dir", "Count", "FirstVal", "LastVal"
        );
        let _ = writeln!(
            report,
            "  {:-<6}-+-{:-<3}-+-{:-<10}-+-{:-<9}-+-{:-<8}-+-{:-<10}",
            "", "", "", "", "", ""
        );
        for entry in &top_io {
            let dir = if entry.is_write { "OUT" } else { "IN " };
            let status_buf: String;
            let status: &str = match entry.target {
                IoTarget::Onboard => "onboard",
                IoTarget::Cbus(slot) => {
                    status_buf = format!("cbus#{slot}");
                    &status_buf
                }
                IoTarget::Unmapped => "UNMAPPED!",
            };
            let _ = writeln!(
                report,
                "  0x{:04X} | {} | {:>10} |    0x{:04X} |   0x{:04X} | {}",
                entry.port, dir, entry.count, entry.first_val, entry.last_val, status
            );
        }
        let _ = writeln!(report);

        let unmapped_io: Vec<DiagnosticIoEntry> = ios
            .iter()
            .filter(|(_, st)| st.target == IoTarget::Unmapped)
            .map(|&((port, is_write), st)| DiagnosticIoEntry {
                port,
                is_write,
                count: st.count,
                first_val: st.first_val,
                last_val: st.last_val,
                target: st.target,
            })
            .collect();

        let _ = writeln!(
            report,
            "### Unmapped I/O Port Accesses ({} entries)",
            unmapped_io.len()
        );
        for entry in &unmapped_io {
            let dir = if entry.is_write { "OUT" } else { "IN " };
            let _ = writeln!(
                report,
                "  0x{:04X} {} count={} first=0x{:04X} last=0x{:04X}",
                entry.port, dir, entry.count, entry.first_val, entry.last_val
            );
        }
        let _ = writeln!(report);

        let mut ints: Vec<((u8, u8), u64)> = self.int_counts.drain().collect();
        ints.sort_by_key(|a| std::cmp::Reverse(a.1));
        let top_soft_ints: Vec<DiagnosticSoftInt> = ints
            .iter()
            .take(20)
            .map(|&((int_num, ah), count)| DiagnosticSoftInt { int_num, ah, count })
            .collect();
        let _ = writeln!(report, "## 9. Top 20 Software INT Calls");
        if top_soft_ints.is_empty() {
            let _ = writeln!(report, "  (none)");
        } else {
            for entry in &top_soft_ints {
                let _ = writeln!(
                    report,
                    "  INT {:02X}h (AH={:02X}h) : count={}",
                    entry.int_num, entry.ah, entry.count
                );
            }
        }
        let _ = writeln!(report);

        let devices_summary = bus.debug_devices_summary();
        let _ = writeln!(
            report,
            "## 10. Peripheral Devices State (after {} frames)",
            window
        );
        let _ = writeln!(report, "{}\n", devices_summary);

        let text_screen_utf8 = bus.read_text_screen_utf8();
        let text_screen_all_lines = bus.read_text_screen_lines(true);
        let _ = writeln!(report, "## 11. Text Screen (UTF-8)");
        if text_screen_utf8.is_empty() {
            let _ = writeln!(report, "  (text display disabled or empty)");
        } else {
            for line in text_screen_utf8.lines() {
                let _ = writeln!(report, "  |{}", line);
            }
        }

        if self.write_to_file {
            let filename = format!("debug_snapshot_{:03}.txt", self.snapshot_seq);
            match fs::write(&filename, &report) {
                Ok(()) => {
                    log::info!(
                        "[PROBE] Wrote {} (exec={} insts, hlt={:.1}%)",
                        filename,
                        self.exec_instructions,
                        hlt_pct
                    );
                }
                Err(e) => {
                    log::error!("[PROBE] Failed to write {}: {}", filename, e);
                }
            }
        }

        self.last_capture = Some(DiagnosticCapture {
            abi_version: SNAPSHOT_ABI_VERSION,
            snapshot,
            devices_summary,
            text_screen_utf8,
            text_screen_all_lines,
            profile: Some(DiagnosticProfileSummary {
                window_frames: window,
                total_cycles,
                executed_instructions: self.exec_instructions,
                hlt_cycles: self.hlt_cycles,
                hlt_loops: self.hlt_loops,
                irq_raised_delta,
                irq_delivered_delta,
                top_hotspots,
                top_io,
                unmapped_io,
                top_soft_ints,
            }),
        });
        self.last_report = Some(report);
    }
}

fn dump_code_window(out: &mut String, bus: &DataBus, cs: u16, ip: u16, before: u16, after: u16) {
    let start = ip.wrapping_sub(before);
    let total = before.saturating_add(after);
    let mut i = 0u16;
    while i < total {
        let line_off = start.wrapping_add(i);
        let _ = write!(out, "  {:04X}:{:04X} :", cs, line_off);
        for j in 0..16u16 {
            if i + j >= total {
                break;
            }
            let cur = line_off.wrapping_add(j);
            let b = bus.peek_segment_u8(cs, cur);
            if cur == ip {
                let _ = write!(out, " [{:02X}]", b);
            } else {
                let _ = write!(out, " {:02X}", b);
            }
        }
        let _ = writeln!(out);
        i += 16;
    }
}
