// SPDX-License-Identifier: GPL-2.0-or-later

use std::collections::VecDeque;

use super::{make_p22_emu_core, make_pc98_machine};
use crate::{
    machine::{Machine, MachineConfig, Pc98Config},
    types::{PC98_BIOS_ROM_SIZE, PC98_DEFAULT_SPEED, PC98_ITF_ROM_SIZE},
};

#[test]
fn p22_step_instruction_and_run_cycles_stop_reasons() {
    use crate::emu_api::StopReason;
    // F800:0000:
    //   B8 34 12  MOV AX, 1234h
    //   40        INC AX
    //   F4        HLT
    //   EB FE     JMP $
    let code = [0xB8, 0x34, 0x12, 0x40, 0xF4, 0xEB, 0xFE];
    let mut core = make_p22_emu_core(&code, true);

    // Step 1: JMP FAR F800:0000 at FFFF:0000
    let r1 = core.step_instruction();
    assert_eq!(r1.stop_reason, StopReason::StepComplete);
    assert_eq!(r1.executed_instructions, 1);
    assert_eq!(core.snapshot().cpu.cs, 0xF800);
    assert_eq!(core.snapshot().cpu.ip, 0x0000);

    // Step 2: MOV AX, 1234h
    let r2 = core.step_instruction();
    assert_eq!(r2.stop_reason, StopReason::StepComplete);
    assert_eq!(core.snapshot().cpu.ax, 0x1234);

    // Step 3: INC AX
    let r3 = core.step_instruction();
    assert_eq!(r3.stop_reason, StopReason::StepComplete);
    assert_eq!(core.snapshot().cpu.ax, 0x1235);

    // Step 4: HLT -> executes HLT instruction
    let r4 = core.step_instruction();
    assert_eq!(r4.stop_reason, StopReason::StepComplete);
    assert_eq!(core.snapshot().cpu.hlt_state, 1);

    // Step 5: CPU is halted -> CpuHalted
    let r5 = core.step_instruction();
    assert_eq!(r5.stop_reason, StopReason::CpuHalted);
    assert_eq!(r5.executed_instructions, 0);

    // run_cycles budget stop on a tight NOP loop
    let loop_code = [0x90, 0xEB, 0xFD]; // NOP; JMP -3
    let mut core2 = make_p22_emu_core(&loop_code, true);
    let rc = core2.run_cycles(200);
    assert_eq!(rc.stop_reason, StopReason::CycleBudget);
    assert!(rc.executed_cycles >= 200);
    assert!(rc.executed_instructions > 10);
}

#[test]
fn p22_observer_pc_breakpoint_stops_before_instruction() {
    use crate::emu_api::{
        ExecutionObserver, InstructionEvent, ObserverControl, RunOptions, StopReason,
    };

    struct PcBreakObserver {
        target_cs: u16,
        target_ip: u16,
    }
    impl ExecutionObserver for PcBreakObserver {
        const WANTS_INSTRUCTION: bool = true;
        fn on_instruction_pre(&mut self, evt: &InstructionEvent) -> ObserverControl {
            if evt.cs == self.target_cs && evt.ip == self.target_ip {
                ObserverControl::Break(42)
            } else {
                ObserverControl::Continue
            }
        }
    }

    // F800:0000: MOV AX, 0x1111 (3B)
    // F800:0003: MOV AX, 0x2222 (3B) <- breakpoint here
    // F800:0006: JMP $
    let code = [0xB8, 0x11, 0x11, 0xB8, 0x22, 0x22, 0xEB, 0xFE];
    let mut core = make_p22_emu_core(&code, true);
    let mut obs = PcBreakObserver {
        target_cs: 0xF800,
        target_ip: 0x0003,
    };

    let res = core.run_cycles_with_observer(10_000, RunOptions::default(), &mut obs);
    assert_eq!(res.stop_reason, StopReason::ObserverBreak(42));
    // Stopped BEFORE executing MOV AX, 0x2222 -> AX must still be 0x1111 and IP == 0x0003!
    let snap = core.snapshot();
    assert_eq!(snap.cpu.cs, 0xF800);
    assert_eq!(snap.cpu.ip, 0x0003);
    assert_eq!(snap.cpu.ax, 0x1111);

    // Resuming with step_instruction executes MOV AX, 0x2222 cleanly!
    let r_step = core.step_instruction();
    assert_eq!(r_step.stop_reason, StopReason::StepComplete);
    assert_eq!(core.snapshot().cpu.ax, 0x2222);
    assert_eq!(core.snapshot().cpu.ip, 0x0006);
}

#[test]
fn p22_observer_memory_io_and_cbus_breakpoints() {
    use crate::emu_api::{
        ExecutionObserver, IoAccessEvent, IoTarget, MemoryAccessEvent, ObserverControl, RunOptions,
        StopReason,
    };

    struct BusWatchObserver {
        saw_mem_write: bool,
        saw_onboard_io: bool,
        saw_cbus_io: bool,
        saw_unmapped_io: bool,
        break_on_cbus: bool,
    }
    impl ExecutionObserver for BusWatchObserver {
        const WANTS_INSTRUCTION: bool = false;
        const WANTS_MEMORY: bool = true;
        const WANTS_IO: bool = true;

        fn on_memory_access(&mut self, evt: &MemoryAccessEvent) -> ObserverControl {
            if evt.is_write && !evt.is_fetch && evt.phys_addr24 == 0x000500 && evt.value == 0x5A {
                self.saw_mem_write = true;
            }
            ObserverControl::Continue
        }

        fn on_io_access(&mut self, evt: &IoAccessEvent) -> ObserverControl {
            match evt.target {
                IoTarget::Onboard if evt.port == 0x0031 && !evt.is_write => {
                    self.saw_onboard_io = true;
                }
                IoTarget::Unmapped if evt.port == 0x0333 && !evt.is_write => {
                    self.saw_unmapped_io = true;
                }
                IoTarget::Cbus(0) if evt.port == 0x0188 && !evt.is_write => {
                    self.saw_cbus_io = true;
                    if self.break_on_cbus {
                        return ObserverControl::Break(99);
                    }
                }
                _ => {}
            }
            ObserverControl::Continue
        }
    }

    // F800:0000:
    //   31 C0        XOR AX, AX
    //   8E D8        MOV DS, AX
    //   C6 06 00 05 5A  MOV BYTE PTR [0500h], 5Ah
    //   E4 31        IN AL, 31h            (Onboard PPI)
    //   BA 33 03     MOV DX, 0333h
    //   EC           IN AL, DX             (Unmapped)
    //   BA 88 01     MOV DX, 0188h
    //   EC           IN AL, DX             (C-Bus Slot 0 Sound86)
    //   EB FE        JMP $
    let code = [
        0x31, 0xC0, 0x8E, 0xD8, 0xC6, 0x06, 0x00, 0x05, 0x5A, 0xE4, 0x31, 0xBA, 0x33, 0x03, 0xEC,
        0xBA, 0x88, 0x01, 0xEC, 0xEB, 0xFE,
    ];
    let mut core = make_p22_emu_core(&code, true);
    let mut obs = BusWatchObserver {
        saw_mem_write: false,
        saw_onboard_io: false,
        saw_cbus_io: false,
        saw_unmapped_io: false,
        break_on_cbus: true,
    };

    let res = core.run_cycles_with_observer(10_000, RunOptions::default(), &mut obs);
    assert_eq!(res.stop_reason, StopReason::ObserverBreak(99));
    assert!(obs.saw_mem_write);
    assert!(obs.saw_onboard_io);
    assert!(obs.saw_unmapped_io);
    assert!(obs.saw_cbus_io);
}

#[test]
fn p22_observer_irq_and_software_int_breakpoints() {
    use crate::emu_api::{
        ExecutionObserver, IrqDeliveredEvent, IrqEvent, ObserverControl, RunOptions,
        SoftwareIntEvent, StopReason,
    };

    struct IntObserver {
        sw_ints: Vec<(u8, u16)>,
        irqs_raised: Vec<u8>,
        irqs_delivered: Vec<(u8, u8)>,
        break_on_sw_int: Option<u8>,
        break_on_irq: Option<u8>,
    }
    impl ExecutionObserver for IntObserver {
        const WANTS_INSTRUCTION: bool = false;
        const WANTS_INTERRUPT: bool = true;

        fn on_software_int(&mut self, evt: &SoftwareIntEvent) -> ObserverControl {
            self.sw_ints.push((evt.int_num, evt.ax));
            if self.break_on_sw_int == Some(evt.int_num) {
                ObserverControl::Break(21)
            } else {
                ObserverControl::Continue
            }
        }

        fn on_irq_raised(&mut self, evt: &IrqEvent) -> ObserverControl {
            self.irqs_raised.push(evt.irq);
            if self.break_on_irq == Some(evt.irq) {
                ObserverControl::Break(100 + evt.irq as u32)
            } else {
                ObserverControl::Continue
            }
        }

        fn on_irq_delivered(&mut self, evt: &IrqDeliveredEvent) -> ObserverControl {
            self.irqs_delivered.push((evt.irq, evt.vector));
            ObserverControl::Continue
        }
    }

    // F800:0000:
    //   B8 00 4C  MOV AX, 4C00h
    //   CD 21     INT 21h
    //   FB        STI
    //   EB FE     JMP $
    let code = [0xB8, 0x00, 0x4C, 0xCD, 0x21, 0xFB, 0xEB, 0xFE];
    let mut core = make_p22_emu_core(&code, true);
    // Point INT 21h (0000:0084) to an IRET at 0000:0600
    core.poke_phys(0x000600, &[0xCF]); // IRET
    core.poke_phys(0x000084, &[0x00, 0x06, 0x00, 0x00]); // 0000:0600

    let mut obs = IntObserver {
        sw_ints: Vec::new(),
        irqs_raised: Vec::new(),
        irqs_delivered: Vec::new(),
        break_on_sw_int: Some(0x21),
        break_on_irq: None,
    };

    let res = core.run_cycles_with_observer(5_000, RunOptions::default(), &mut obs);
    assert_eq!(res.stop_reason, StopReason::ObserverBreak(21));
    assert_eq!(obs.sw_ints, vec![(0x21, 0x4C00)]);

    // Now break on IRQ 1 (Keyboard) raised by pushing a deterministic key press!
    obs.break_on_sw_int = None;
    obs.break_on_irq = Some(1);
    core.push_key(0x1D, true);
    let res2 = core.run_cycles_with_observer(200_000, RunOptions::default(), &mut obs);
    assert_eq!(res2.stop_reason, StopReason::ObserverBreak(101));
    assert!(obs.irqs_raised.contains(&1));
}

#[test]
fn p22_observer_dma_transfer_hook() {
    use crate::emu_api::{DmaDirection, DmaTransferEvent, ExecutionObserver, ObserverControl};
    use crate::machine::observer::OBS_DMA;

    // Verify FDC DMA read emits DmaTransferEvent when OBS_DMA is active on DataBus
    let mut bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    bios[0] = 0x90;
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let mut m = make_pc98_machine(bios, itf);

    // Mount a minimal 1.25MB (2HD) floppy with known sector 0 signature
    let mut fdd = vec![0u8; 1_261_568];
    fdd[0] = 0xDE;
    fdd[1] = 0xAD;
    m.insert_disk(0, fdd, None).expect("insert 2HD");

    // Program DMAC ch2 (1MB FDC): write-to-memory (0x46), addr=0x2000, count=1 (2 bytes), unmask ch2
    m.data_bus.write_port_u8(0x19, 0x00); // clear flipflop
    m.data_bus.write_port_u8(0x09, 0x00); // addr lo
    m.data_bus.write_port_u8(0x09, 0x20); // addr hi = 0x2000
    m.data_bus.write_port_u8(0x0B, 0x01); // count lo = 1 (2 bytes)
    m.data_bus.write_port_u8(0x0B, 0x00); // count hi
    m.data_bus.write_port_u8(0x23, 0x00); // ch2 page = 0
    m.data_bus.write_port_u8(0x17, 0x46); // single, write-to-mem, ch2
    m.data_bus.write_port_u8(0x15, 0x02); // unmask ch2

    // Enable DMA observation on DataBus and trigger FDC Read Data (C=0,H=0,R=1,N=3)
    m.data_bus.set_observe_mask(OBS_DMA);
    m.data_bus.write_port_u8(0x94, 0x18);
    for &b in &[0x46u8, 0x00, 0x00, 0x00, 0x01, 0x03, 0x08, 0x35, 0xFF] {
        m.data_bus.write_port_u8(0x92, b);
    }

    struct DmaCollector(Vec<DmaTransferEvent>);
    impl ExecutionObserver for DmaCollector {
        const WANTS_INSTRUCTION: bool = false;
        const WANTS_DMA: bool = true;
        fn on_dma_transfer(&mut self, evt: &DmaTransferEvent) -> ObserverControl {
            self.0.push(*evt);
            ObserverControl::Continue
        }
    }

    let events = m.data_bus.take_observed_events();
    let mut collector = DmaCollector(Vec::new());
    for evt in &events {
        if let crate::machine::observer::BusEvent::Dma(d) = evt {
            collector.on_dma_transfer(d);
        }
    }
    m.data_bus.set_observe_mask(0);

    assert_eq!(collector.0.len(), 2);
    assert_eq!(collector.0[0].ch, 2);
    assert_eq!(collector.0[0].phys_addr24, 0x002000);
    assert_eq!(collector.0[0].byte_val, 0xDE);
    assert_eq!(collector.0[0].dir, DmaDirection::WriteToMemory);
    assert!(!collector.0[0].is_tc);
    assert_eq!(collector.0[1].phys_addr24, 0x002001);
    assert_eq!(collector.0[1].byte_val, 0xAD);
    assert!(collector.0[1].is_tc);
}

#[test]
fn p22_system_snapshot_pod_and_side_effect_free_memory_api() {
    use crate::emu_api::{CBUS_KIND_SOUND86, CPU_MODEL_V30};

    let code = [0x90, 0xEB, 0xFD];
    let mut core = make_p22_emu_core(&code, true);
    let _ = core.step_instruction();

    // Side-effect-free poke_phys / peek_phys / peek_seg_off
    core.poke_phys(0x001234, &[0x11, 0x22, 0x33, 0x44]);
    let mut buf = [0u8; 4];
    core.peek_phys(0x001234, &mut buf);
    assert_eq!(buf, [0x11, 0x22, 0x33, 0x44]);

    let mut seg_buf = [0u8; 4];
    core.peek_seg_off(0x0123, 0x0004, &mut seg_buf);
    assert_eq!(seg_buf, [0x11, 0x22, 0x33, 0x44]);

    // TVRAM & G-RAM side-effect-free inspection
    core.poke_phys(0x0A0000, &[0x41, 0x00]);
    let tvram = core.read_tvram();
    assert_eq!(tvram[0], 0x41);
    core.poke_phys(0x0A8000, &[0xAA]);
    let plane_b = core.read_gram_plane(0, 0).expect("bank 0 plane B");
    assert_eq!(plane_b[0], 0xAA);
    assert!(core.read_gram_plane(2, 0).is_none());

    // SystemSnapshot consistency
    let snap = core.snapshot();
    assert_eq!(snap.cpu.cpu_model, CPU_MODEL_V30);
    assert_eq!(snap.cpu.cs, 0xF800);
    assert_eq!(snap.cpu.ip, 0x0000);
    assert_eq!(snap.cpu.phys_pc, 0x0F8000);
    assert_eq!(snap.pic.master.int_offset, 0x08);
    assert_eq!(snap.pic.slave.int_offset, 0x10);
    assert_eq!(snap.sys_io.itf_bank, 1);
    assert_eq!(snap.cbus.slots[0].kind, CBUS_KIND_SOUND86);
    assert_eq!(snap.cbus.slots[0].enabled, 1);
}

#[test]
fn p22_text_screen_utf8_ank_kana_box_and_kanji() {
    // Enable Master GDC text display (0x0D to port 0x62) and inspect UTF-8 text screen!
    // F800:0000: B0 0D E6 62 EB FE (MOV AL, 0Dh; OUT 62h, AL; JMP $)
    let code = [0xB0, 0x0D, 0xE6, 0x62, 0xEB, 0xFE];
    let mut core = make_p22_emu_core(&code, true);
    let _ = core.run_cycles(200);

    // Helper to write an ANK cell at (row, col) with visible attribute (0xE1)
    let write_ank = |core: &mut crate::emu_api::EmuCore, row: u32, col: u32, ch: u8, attr: u8| {
        let cell = row * 80 + col;
        core.poke_phys(0x0A0000 + cell * 2, &[ch, 0x00]);
        core.poke_phys(0x0A2000 + cell * 2, &[attr, 0x00]);
    };
    // Helper to write a PC-98 2-cell JIS X 0208 Kanji at (row, col..col+1)
    let write_jis = |core: &mut crate::emu_api::EmuCore, row: u32, col: u32, jis1: u8, jis2: u8| {
        let ku = jis1 - 0x20;
        let c0 = row * 80 + col;
        let c1 = c0 + 1;
        core.poke_phys(0x0A0000 + c0 * 2, &[ku, jis2]);
        core.poke_phys(0x0A0000 + c1 * 2, &[ku | 0x80, jis2]);
        core.poke_phys(0x0A2000 + c0 * 2, &[0xE1, 0x00]);
        core.poke_phys(0x0A2000 + c1 * 2, &[0xE1, 0x00]);
    };

    // Row 0: "PC-98 " + hidden 'X' (attr=0xE0, ST=0 -> space) + "ｱｲ" (0xB1, 0xB2)
    for (i, &b) in b"PC-98 ".iter().enumerate() {
        write_ank(&mut core, 0, i as u32, b, 0xE1);
    }
    write_ank(&mut core, 0, 6, b'X', 0xE0); // hidden!
    write_ank(&mut core, 0, 7, 0xB1, 0xE1); // ｱ
    write_ank(&mut core, 0, 8, 0xB2, 0xE1); // ｲ

    // Row 1: Kanji "あ漢①" (JIS 0x2422, 0x3441, NEC row13 0x2D21)
    write_jis(&mut core, 1, 0, 0x24, 0x22); // あ
    write_jis(&mut core, 1, 2, 0x34, 0x41); // 漢
    write_jis(&mut core, 1, 4, 0x2D, 0x21); // ①

    // Row 2: PC-98 ANK box drawing "┌─┐" (0x98, 0x95, 0x99) + "円" (0xF1)
    write_ank(&mut core, 2, 0, 0x98, 0xE1);
    write_ank(&mut core, 2, 1, 0x95, 0xE1);
    write_ank(&mut core, 2, 2, 0x99, 0xE1);
    write_ank(&mut core, 2, 3, 0xF1, 0xE1);

    let lines = core.read_text_screen_lines(false);
    assert!(lines.len() >= 25);
    assert_eq!(lines[0], "PC-98  ｱｲ");
    assert_eq!(lines[1], "あ漢①");
    assert_eq!(lines[2], "┌─┐円");

    let utf8 = core.read_text_screen_utf8();
    assert!(utf8.contains("PC-98  ｱｲ"));
    assert!(utf8.contains("あ漢①"));
    assert!(utf8.contains("┌─┐円"));
}

#[test]
fn p22_frame_output_and_headless_determinism() {
    use crate::emu_api::{FrameCaptureOptions, StopReason};

    // Simple deterministic loop exercising memory, I/O, and CPU registers
    // F800:0000: 40 (INC AX); E6 5F (OUT 5Fh, AL); EB FB (JMP -5)
    let code = [0x40, 0xE6, 0x5F, 0xEB, 0xFB];
    let mut core_a = make_p22_emu_core(&code, true);
    let mut core_b = make_p22_emu_core(&code, true);

    let capture = FrameCaptureOptions {
        include_tvram: true,
        include_palette: true,
        include_snapshot: true,
        include_text_utf8: true,
        skip_render: false,
    };

    core_a.push_key(0x1D, true);
    core_b.push_key(0x1D, true);

    let out_a = core_a.step_frame_queued(capture);
    let out_b = core_b.step_frame_queued(capture);

    assert_eq!(out_a.run_result.stop_reason, StopReason::FrameComplete);
    assert_eq!(out_a.frame_number, 1);
    assert!(out_a.total_cycles > 0);
    assert_eq!(out_a.framebuffer.width, 640);
    assert_eq!(out_a.framebuffer.height, 400);
    assert!(!out_a.audio_samples.is_empty());
    assert!(out_a.tvram.as_ref().is_some_and(|v| v.len() == 0x4000));
    assert!(out_a.palette.is_some());
    assert!(out_a.snapshot.is_some());
    assert!(out_a.text_utf8.is_some());

    // Strict headless determinism across two independent EmuCore instances
    assert_eq!(out_a.run_result, out_b.run_result);
    assert_eq!(out_a.total_cycles, out_b.total_cycles);
    assert_eq!(out_a.snapshot, out_b.snapshot);
    assert_eq!(out_a.framebuffer.pixels, out_b.framebuffer.pixels);
    assert_eq!(out_a.audio_samples, out_b.audio_samples);
}

#[test]
fn p22_debug_probe_observer_generates_report() {
    let code = [0xE4, 0x31, 0x90, 0xEB, 0xFB]; // IN AL, 31h; NOP; JMP -5
    let mut core = make_p22_emu_core(&code, true);
    core.start_debug_probe(2, false);

    let mut events = VecDeque::new();
    let _ = core.run_frame(&mut events);
    assert!(core.take_debug_probe_report().is_none()); // still profiling frame 2/2

    let _ = core.run_frame(&mut events);
    let report = core
        .take_debug_probe_report()
        .expect("report ready after 2 frames");
    assert!(report.contains("QuteBee Debug Snapshot #001"));
    assert!(report.contains("0x0031"));
    assert!(report.contains("## 11. Text Screen (UTF-8)"));
}

#[test]
fn p22_poke_phys_respects_extended_bank_windows() {
    let config = MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            cpu: crate::machine::CpuModel::I286,
            ext_mem_kb: 1024,
            bios_data: Some(vec![0x90; PC98_BIOS_ROM_SIZE]),
            itf_data: Some(vec![0x90; PC98_ITF_ROM_SIZE]),
            ..Pc98Config::default()
        },
    };
    let mut m = Machine::new();
    m.init(config);

    // Seed conventional RAM (0x080010) and TVRAM (0x0A0010)
    m.poke_phys(0x08_0010, &[0x11]);
    m.poke_phys(0x0A_0010, &[0x22]);

    // Map 0x100000..=0x11FFFF into 0x080000..=0x09FFFF (port 0x0461)
    // and 0x120000..=0x13FFFF into 0x0A0000..=0x0BFFFF (port 0x0463)
    m.data_bus.write_port_u8(0x0461, 0x10);
    m.data_bus.write_port_u8(0x0463, 0x12);

    m.poke_phys(0x08_0010, &[0xAA]);
    m.poke_phys(0x0A_0010, &[0xBB]);

    let mut b = [0u8; 1];
    m.peek_phys(0x08_0010, &mut b);
    assert_eq!(b, [0xAA]);
    m.peek_phys(0x10_0010, &mut b);
    assert_eq!(b, [0xAA]);

    m.peek_phys(0x0A_0010, &mut b);
    assert_eq!(b, [0xBB]);
    m.peek_phys(0x12_0010, &mut b);
    assert_eq!(b, [0xBB]);

    // Restoring default banks must leave underlying conventional RAM / TVRAM untouched
    m.data_bus.write_port_u8(0x0461, 0x08);
    m.data_bus.write_port_u8(0x0463, 0x0A);
    m.peek_phys(0x08_0010, &mut b);
    assert_eq!(b, [0x11]);
    m.peek_phys(0x0A_0010, &mut b);
    assert_eq!(b, [0x22]);
}

#[test]
fn d1_poke_seg_off_flushes_prefetch_and_updates_ram() {
    use crate::emu_api::{CpuRegPatch, StopReason};

    // F800:0000: NOP; JMP FAR 0000:0500
    let itf_code = [0x90, 0xEA, 0x00, 0x05, 0x00, 0x00];
    let mut core = make_p22_emu_core(&itf_code, true);

    // Write initial code at 0000:0500: MOV AX, 0x1111; NOP; MOV AX, 0x2222
    core.poke_seg_off(0x0000, 0x0500, &[0xB8, 0x11, 0x11, 0x90, 0xB8, 0x22, 0x22]);
    let mut readback = [0u8; 7];
    core.peek_seg_off(0x0000, 0x0500, &mut readback);
    assert_eq!(readback, [0xB8, 0x11, 0x11, 0x90, 0xB8, 0x22, 0x22]);

    // Jump straight to 0000:0500 via CpuRegPatch and execute MOV AX, 0x1111
    core.apply_cpu_patch(&CpuRegPatch::empty().with_cs_ip(0x0000, 0x0500))
        .expect("patch CS:IP");
    assert_eq!(
        core.step_instruction().stop_reason,
        StopReason::StepComplete
    );
    assert_eq!(core.snapshot().cpu.ax, 0x1111);

    // Patch the upcoming instruction (within 6-byte prefetch distance!) to MOV AX, 0x7777
    core.poke_seg_off(0x0000, 0x0504, &[0xB8, 0x77, 0x77]);
    assert_eq!(
        core.step_instruction().stop_reason,
        StopReason::StepComplete
    ); // NOP
    assert_eq!(
        core.step_instruction().stop_reason,
        StopReason::StepComplete
    ); // patched MOV AX
    assert_eq!(core.snapshot().cpu.ax, 0x7777);
}

#[test]
fn d1_cpu_reg_patch_updates_real_mode_regs_flags_and_seg_cache() {
    use crate::emu_api::CpuRegPatch;

    let mut core = make_p22_emu_core(&[0x90, 0xEB, 0xFD], true);
    let patch = CpuRegPatch::empty()
        .with_ax(0x1234)
        .with_bx(0x5678)
        .with_cx(0x9ABC)
        .with_dx(0xDEF0)
        .with_sp(0x4000)
        .with_bp(0x4100)
        .with_si(0x0100)
        .with_di(0x0200)
        .with_ds(0x2000)
        .with_es(0x3000)
        .with_ss(0x1000)
        .with_cs_ip(0x0800, 0x0010)
        .with_flags(0x0241); // CF=1, ZF=1, IF=1

    core.apply_cpu_patch(&patch).expect("apply_cpu_patch");
    let cpu = core.snapshot().cpu;
    assert_eq!(cpu.ax, 0x1234);
    assert_eq!(cpu.bx, 0x5678);
    assert_eq!(cpu.cx, 0x9ABC);
    assert_eq!(cpu.dx, 0xDEF0);
    assert_eq!(cpu.sp, 0x4000);
    assert_eq!(cpu.bp, 0x4100);
    assert_eq!(cpu.si, 0x0100);
    assert_eq!(cpu.di, 0x0200);
    assert_eq!(cpu.ds, 0x2000);
    assert_eq!(cpu.es, 0x3000);
    assert_eq!(cpu.ss, 0x1000);
    assert_eq!(cpu.cs, 0x0800);
    assert_eq!(cpu.ip, 0x0010);
    assert_eq!(cpu.phys_pc, 0x08010);
    assert_eq!(cpu.seg_cache[0].base, 0x30000); // ES
    assert_eq!(cpu.seg_cache[1].base, 0x08000); // CS
    assert_eq!(cpu.seg_cache[2].base, 0x10000); // SS
    assert_eq!(cpu.seg_cache[3].base, 0x20000); // DS
    assert_eq!(cpu.flags & 0x0241, 0x0241);
    assert_eq!(cpu.prefetch_len, 0);
}

#[test]
fn d1_skip_render_returns_empty_framebuffer() {
    use crate::emu_api::FrameCaptureOptions;

    let mut core = make_p22_emu_core(&[0x90, 0xEB, 0xFD], true);
    let skipped = core.step_frame_queued(FrameCaptureOptions {
        skip_render: true,
        include_snapshot: true,
        ..FrameCaptureOptions::default()
    });
    assert!(skipped.framebuffer.pixels.is_empty());
    assert_eq!(skipped.framebuffer.width, 0);
    assert_eq!(skipped.framebuffer.height, 0);
    assert!(skipped.snapshot.is_some());

    let rendered = core.step_frame_queued(FrameCaptureOptions::default());
    assert!(!rendered.framebuffer.pixels.is_empty());
    assert_eq!(rendered.framebuffer.width, 640);
    assert_eq!(rendered.framebuffer.height, 400);
}

#[test]
fn d1_hdd_cow_overlay_never_modifies_host_file() {
    use crate::emu_api::HddImage;
    use crate::machine::modules::disk::hdd::SASI_SPECS;

    let tmp_path = std::env::temp_dir().join(format!(
        "qutebee_d1_cow_{}_{}.hdi",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));

    // Create minimal 5MB HDI file
    let body = SASI_SPECS[0].body_bytes() as usize;
    let mut raw = vec![0u8; 4096 + body];
    raw[8..12].copy_from_slice(&4096u32.to_le_bytes());
    raw[12..16].copy_from_slice(&(body as u32).to_le_bytes());
    raw[16..20].copy_from_slice(&256u32.to_le_bytes());
    raw[20..24].copy_from_slice(&33u32.to_le_bytes());
    raw[24..28].copy_from_slice(&4u32.to_le_bytes());
    raw[28..32].copy_from_slice(&153u32.to_le_bytes());
    raw[4096] = 0xAA;
    std::fs::write(&tmp_path, &raw).expect("write temp HDI");

    {
        let mut img = HddImage::open_cow(&tmp_path).expect("open_cow");
        assert!(img.is_cow());
        let mut sec = [0u8; 256];
        img.read_sector(0, &mut sec).expect("read original");
        assert_eq!(sec[0], 0xAA);

        sec[0] = 0x55;
        img.write_sector(0, &sec).expect("write CoW");
        assert_eq!(img.dirty_sector_count(), 1);

        let mut verify = [0u8; 256];
        img.read_sector(0, &mut verify).expect("read patched");
        assert_eq!(verify[0], 0x55);

        img.flush().expect("flush is no-op in CoW mode");
    }

    // Host file must remain completely untouched
    let after = std::fs::read(&tmp_path).expect("read back host file");
    assert_eq!(after[4096], 0xAA);
    let _ = std::fs::remove_file(&tmp_path);
}
