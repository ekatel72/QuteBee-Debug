// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust and modified from XTulator (`XTulator/machine.c`, `cpu/cpu.c`).
// Original work: Copyright (C) 2020 Mike Chambers (GPL-2.0-or-later).

use super::{
    cpu::{CpuFault, CpuRegPatch, REG_BP, REG_CS, REG_SS},
    debug_probe::{DiagnosticCapture, PROFILE_FRAMES},
    modules::{
        audio::{pc98_mpu98ii::Mpu98iiStatus, sf2_synth::LoadedSoundFont},
        disk::{fdc::FddDriveStatus, hdd::SasiDriveStatus},
        video::pc98_grcg::PC98_GRAM_PLANE_SIZE,
    },
    observer::{
        observer_bus_mask, BusEvent, ExecutionLimit, ExecutionObserver, InstructionEvent,
        InstructionPostEvent, IrqDeliveredEvent, NoopObserver, RunOptions, RunResult, StopReason,
    },
    snapshot::{SystemSnapshot, SNAPSHOT_ABI_VERSION},
    AudioVolumeConfig, Machine, ResetKind,
};
use crate::{
    machine::{cpu::BYTE_REG_TABLE, modules::disk::hdd::DiskActivityKind},
    sync_state::{EmuInputEvent, EmuInputKind},
    types::{TimerCalleeId, DEBUG2_FIRED},
};
use anyhow::Result;
use std::{collections::VecDeque, path::PathBuf, sync::atomic::Ordering};

#[cfg(debug_assertions)]
#[allow(unused)]
use crate::types::LOGGING_ENABLED;

impl Machine {
    pub fn insert_disk(
        &mut self,
        drive_num: usize,
        data: Vec<u8>,
        path: Option<PathBuf>,
    ) -> Result<()> {
        self.data_bus.pc98_fdc_insert(drive_num, data, path)
    }

    pub fn insert_disk_with_protect(
        &mut self,
        drive_num: usize,
        data: Vec<u8>,
        path: Option<PathBuf>,
        force_write_protect: bool,
    ) -> Result<()> {
        self.data_bus
            .pc98_fdc_insert_with_protect(drive_num, data, path, force_write_protect)
    }

    pub fn eject_disk(&mut self, drive_num: usize) -> Result<()> {
        self.data_bus.pc98_fdc_eject(drive_num)
    }

    pub fn set_disk_write_protected(&mut self, drive_num: usize, protected: bool) -> Result<()> {
        self.data_bus
            .pc98_fdc_set_write_protected(drive_num, protected)
    }

    pub fn fdd_statuses(&self) -> [FddDriveStatus; 2] {
        self.data_bus.pc98_fdd_statuses()
    }

    pub fn hdd_statuses(&self) -> [SasiDriveStatus; 2] {
        self.data_bus.pc98_hdd_statuses()
    }

    pub fn has_dirty_disk(&self) -> bool {
        self.data_bus.has_dirty_pc98_fdc() || self.data_bus.has_dirty_pc98_sasi()
    }

    pub fn flush_to_disk(&mut self) -> Result<()> {
        self.data_bus.flush_pc98_fdc_to_disk()?;
        self.data_bus.flush_pc98_sasi_to_disk()?;
        Ok(())
    }

    pub fn reset(&mut self, kind: ResetKind) -> Result<()> {
        self.debug_probe.cancel();
        self.frame_number = 0;
        self.cpu.hard_reset();
        self.data_bus.reset(kind == ResetKind::Hard)
    }

    pub fn frame_number(&self) -> u64 {
        self.frame_number
    }

    pub fn total_cycles(&self) -> u64 {
        self.cpu.cycles()
    }

    /// Starts an internal `DebugProbe` profiling window (works in both debug and release builds).
    pub fn start_debug_probe(&mut self, frames: u32, write_to_file: bool) {
        self.debug_probe
            .start(&self.cpu, &self.data_bus, frames, write_to_file);
    }

    /// Returns the most recently completed `DebugProbe` report (if any).
    pub fn take_debug_probe_report(&mut self) -> Option<String> {
        self.debug_probe.take_last_report()
    }

    pub fn is_debug_probe_active(&self) -> bool {
        self.debug_probe.is_active()
    }

    /// Returns the most recently completed structured diagnostic capture (if any).
    pub fn take_diagnostic_capture(&mut self) -> Option<DiagnosticCapture> {
        self.debug_probe.take_last_capture()
    }

    /// Captures an immediate structured diagnostic snapshot without running a profiling window.
    pub fn capture_instant_diagnostic(&self) -> DiagnosticCapture {
        DiagnosticCapture {
            abi_version: SNAPSHOT_ABI_VERSION,
            snapshot: self.snapshot(),
            devices_summary: self.data_bus.debug_devices_summary(),
            text_screen_utf8: self.data_bus.read_text_screen_utf8(),
            text_screen_all_lines: self.data_bus.read_text_screen_lines(true),
            profile: None,
        }
    }

    pub fn debug_devices_summary(&self) -> String {
        self.data_bus.debug_devices_summary()
    }

    /// Captures a complete C-ABI-friendly POD snapshot of the machine without side effects.
    pub fn snapshot(&self) -> SystemSnapshot {
        SystemSnapshot {
            frame_number: self.frame_number,
            total_cycles: self.cpu.cycles(),
            cpu_freq_hz: self.data_bus.timing_freq(),
            target_frame_rate_hz: self.data_bus.target_frame_rate_hz(),
            io_wait_enabled: u8::from(self.data_bus.io_wait_enabled()),
            _pad: [0; 7],
            cpu: self.cpu.snapshot(),
            pic: self.data_bus.pic_snapshot(),
            pit: self.data_bus.pit_snapshot(),
            dmac: self.data_bus.dmac_snapshot(),
            ppi: self.data_bus.ppi_snapshot(),
            sys_io: self.data_bus.sys_io_snapshot(),
            _pad_gdc: 0,
            gdc: self.data_bus.gdc_snapshot(),
            cbus: self.data_bus.cbus_snapshot(),
            _pad_tail: 0,
        }
    }

    pub fn peek_phys(&self, addr24: u32, dst: &mut [u8]) {
        self.data_bus.peek_phys(addr24, dst);
    }

    pub fn poke_phys(&mut self, addr24: u32, src: &[u8]) {
        self.data_bus.poke_phys(addr24, src);
        // Flush prefetch queue so patched code near CS:IP is never fetched stale.
        self.cpu.flush_prefetch();
    }

    pub fn peek_seg_off(&self, seg: u16, off: u16, dst: &mut [u8]) {
        self.data_bus.peek_seg_off(seg, off, dst);
    }

    pub fn poke_seg_off(&mut self, seg: u16, off: u16, src: &[u8]) {
        self.data_bus.poke_seg_off(seg, off, src);
        // Flush prefetch queue so patched code near CS:IP is never fetched stale.
        self.cpu.flush_prefetch();
    }

    pub fn apply_cpu_patch(&mut self, patch: &CpuRegPatch) -> std::result::Result<(), String> {
        self.cpu.apply_patch(&mut self.data_bus, patch)
    }

    pub fn read_tvram(&self) -> [u8; 0x4000] {
        self.data_bus.read_tvram()
    }

    pub fn read_gram_plane(&self, bank: usize, plane: usize) -> Option<[u8; PC98_GRAM_PLANE_SIZE]> {
        self.data_bus.read_gram_plane(bank, plane)
    }

    pub fn read_text_screen_utf8(&self) -> String {
        self.data_bus.read_text_screen_utf8()
    }

    pub fn read_text_screen_lines(&self, include_when_display_off: bool) -> Vec<String> {
        self.data_bus
            .read_text_screen_lines(include_when_display_off)
    }

    /// Executes one instruction without an observer (zero-cost `NoopObserver`).
    pub fn step_instruction(&mut self) -> RunResult {
        let mut empty = VecDeque::new();
        self.step_instruction_with_observer(&mut empty, &mut NoopObserver)
    }

    /// Executes one instruction with a custom `ExecutionObserver`.
    pub fn step_instruction_with_observer<O: ExecutionObserver>(
        &mut self,
        input_events: &mut VecDeque<EmuInputEvent>,
        observer: &mut O,
    ) -> RunResult {
        self.execute_with_observer(
            ExecutionLimit::SingleStep,
            RunOptions {
                stop_on_halt: true,
                stop_on_cpu_reset: true,
            },
            input_events,
            observer,
        )
    }

    /// Executes up to `max_cycles` CPU cycles without an observer (`NoopObserver`).
    pub fn run_cycles(
        &mut self,
        max_cycles: u64,
        input_events: &mut VecDeque<EmuInputEvent>,
    ) -> RunResult {
        self.run_cycles_with_observer(
            max_cycles,
            RunOptions::default(),
            input_events,
            &mut NoopObserver,
        )
    }

    /// Executes up to `max_cycles` CPU cycles with a custom `ExecutionObserver`.
    pub fn run_cycles_with_observer<O: ExecutionObserver>(
        &mut self,
        max_cycles: u64,
        options: RunOptions,
        input_events: &mut VecDeque<EmuInputEvent>,
        observer: &mut O,
    ) -> RunResult {
        self.execute_with_observer(
            ExecutionLimit::Cycles(max_cycles),
            options,
            input_events,
            observer,
        )
    }

    /// Executes one video frame. Uses zero-cost `NoopObserver` in normal operation,
    /// or automatically routes through the built-in `DebugProbe` when profiling is active.
    pub fn run_frame(&mut self, input_events: &mut VecDeque<EmuInputEvent>) -> RunResult {
        if DEBUG2_FIRED.swap(false, Ordering::Relaxed) {
            self.start_debug_probe(PROFILE_FRAMES, true);
        }

        if self.debug_probe.is_active() {
            let mut probe = std::mem::take(&mut self.debug_probe);
            let res = self.run_frame_with_observer(input_events, &mut probe);
            let snapshot = self.snapshot();
            probe.on_frame_end(&self.cpu, &self.data_bus, snapshot);
            self.debug_probe = probe;
            res
        } else {
            self.run_frame_with_observer(input_events, &mut NoopObserver)
        }
    }

    /// Executes one video frame with a caller-supplied `ExecutionObserver`.
    pub fn run_frame_with_observer<O: ExecutionObserver>(
        &mut self,
        input_events: &mut VecDeque<EmuInputEvent>,
        observer: &mut O,
    ) -> RunResult {
        let cycles = self.cpu.cycles();
        self.data_bus.reset_cycles(cycles);
        let res = self.execute_with_observer(
            ExecutionLimit::Frame,
            RunOptions::default(),
            input_events,
            observer,
        );
        self.data_bus.pcspeaker_tick();
        if res.stop_reason == StopReason::FrameComplete {
            self.frame_number = self.frame_number.saturating_add(1);
        }
        res
    }

    /// Convenience wrapper around `run_frame` that discards `RunResult`.
    pub fn execute_frame(&mut self, input_events: &mut VecDeque<EmuInputEvent>) {
        let _ = self.run_frame(input_events);
    }

    pub fn drain_audio_samples(&mut self) -> Vec<f32> {
        self.data_bus.drain_audio_samples()
    }

    pub fn set_clock_mhz(&mut self, clock_mhz: f64) -> f64 {
        let old_freq = self.spd_ctrl.max_cycles_per_sec();
        let applied = self
            .spd_ctrl
            .set_speed(clock_mhz, self.data_bus.timing_mut());
        let new_freq = self.spd_ctrl.max_cycles_per_sec();
        self.data_bus.on_cpu_freq_changed(old_freq, new_freq);
        applied
    }

    pub fn clock_mhz(&self) -> f64 {
        self.spd_ctrl.clock_mhz()
    }

    pub fn target_frame_rate_hz(&self) -> f64 {
        self.data_bus.target_frame_rate_hz()
    }

    pub fn set_io_wait_enabled(&mut self, enabled: bool) {
        self.data_bus.set_io_wait_enabled(enabled);
    }

    pub fn io_wait_enabled(&self) -> bool {
        self.data_bus.io_wait_enabled()
    }

    pub fn set_rtc_clock_source(&mut self, source: super::RtcClockSource) {
        self.data_bus.set_rtc_clock_source(source);
    }

    pub fn dipsw(&self) -> [u8; 3] {
        self.data_bus.dipsw()
    }

    pub fn set_dipsw(&mut self, dipsw: [u8; 3]) {
        self.data_bus.set_dipsw(dipsw);
    }

    pub fn memsw(&self) -> [u8; 8] {
        self.data_bus.memsw()
    }

    pub fn set_memsw(&mut self, memsw: [u8; 8]) {
        self.data_bus.set_memsw(memsw);
    }

    pub fn set_audio_volumes(&mut self, volume: AudioVolumeConfig) {
        self.data_bus.set_audio_volumes(volume);
    }

    pub fn set_midi_soundfont(
        &mut self,
        loaded: Option<LoadedSoundFont>,
    ) -> std::result::Result<(), String> {
        self.data_bus.set_midi_soundfont(loaded)
    }

    pub fn midi_sf2_error(&self) -> Option<String> {
        self.data_bus.midi_sf2_error()
    }

    pub fn mpu98ii_status(&self) -> Mpu98iiStatus {
        self.data_bus.mpu98ii_status()
    }

    pub fn take_fdd_activity(&mut self) -> [DiskActivityKind; 2] {
        self.data_bus.take_pc98_fdd_activity()
    }

    pub fn take_hdd_activity(&mut self) -> [DiskActivityKind; 2] {
        self.data_bus.take_pc98_hdd_activity()
    }

    /// Unified static-dispatch execution engine shared by `step_instruction`, `run_cycles`, and `run_frame`.
    pub fn execute_with_observer<O: ExecutionObserver>(
        &mut self,
        limit: ExecutionLimit,
        options: RunOptions,
        input_events: &mut VecDeque<EmuInputEvent>,
        observer: &mut O,
    ) -> RunResult {
        let bus_mask = observer_bus_mask::<O>();
        let prev_mask = self.data_bus.observe_mask();
        if bus_mask != 0 {
            self.data_bus.set_observe_mask(bus_mask);
        }
        let res = self.execute_with_observer_inner(limit, options, input_events, observer);
        if bus_mask != 0 {
            self.data_bus.set_observe_mask(prev_mask);
        }
        res
    }

    fn execute_with_observer_inner<O: ExecutionObserver>(
        &mut self,
        limit: ExecutionLimit,
        options: RunOptions,
        input_events: &mut VecDeque<EmuInputEvent>,
        observer: &mut O,
    ) -> RunResult {
        let start_cycles = self.cpu.cycles();
        let mut executed_instructions: u64 = 0;
        let mut loop_count: u32 = 0;

        loop {
            let elapsed_cycles = self.cpu.cycles().saturating_sub(start_cycles);
            match limit {
                ExecutionLimit::Frame => {
                    if self.data_bus.remaining_cycles() == 0 {
                        return RunResult {
                            stop_reason: StopReason::FrameComplete,
                            executed_instructions,
                            executed_cycles: elapsed_cycles,
                        };
                    }
                }
                ExecutionLimit::Cycles(budget) => {
                    if elapsed_cycles >= budget {
                        return RunResult {
                            stop_reason: StopReason::CycleBudget,
                            executed_instructions,
                            executed_cycles: elapsed_cycles,
                        };
                    }
                }
                ExecutionLimit::SingleStep => {
                    if executed_instructions >= 1 {
                        return RunResult {
                            stop_reason: StopReason::StepComplete,
                            executed_instructions,
                            executed_cycles: elapsed_cycles,
                        };
                    }
                }
            }

            if self.data_bus.take_cpu_reset_request() {
                self.cpu.reset();
                if options.stop_on_cpu_reset {
                    return RunResult {
                        stop_reason: StopReason::CpuReset,
                        executed_instructions,
                        executed_cycles: self.cpu.cycles().saturating_sub(start_cycles),
                    };
                }
            }

            if !self.cpu.hltstate() && self.cpu.trap_toggle() {
                self.cpu.deliver_hardware_int(&mut self.data_bus, 1, false);
                self.data_bus.update_timing(self.cpu.cycles());
                let shutdown_reset = self.data_bus.take_cpu_shutdown_reset_occurred();
                if let Some(id) = self.dispatch_bus_events(observer) {
                    return RunResult {
                        stop_reason: StopReason::ObserverBreak(id),
                        executed_instructions,
                        executed_cycles: self.cpu.cycles().saturating_sub(start_cycles),
                    };
                }
                if shutdown_reset && options.stop_on_cpu_reset {
                    return RunResult {
                        stop_reason: StopReason::CpuReset,
                        executed_instructions,
                        executed_cycles: self.cpu.cycles().saturating_sub(start_cycles),
                    };
                }
                if O::WANTS_INTERRUPT {
                    if let Some(id) = observer
                        .on_irq_delivered(&IrqDeliveredEvent {
                            irq: 0xFF,
                            vector: 1,
                        })
                        .break_id()
                    {
                        return RunResult {
                            stop_reason: StopReason::ObserverBreak(id),
                            executed_instructions,
                            executed_cycles: self.cpu.cycles().saturating_sub(start_cycles),
                        };
                    }
                }
            }

            if !self.cpu.skip_intr() {
                if let Some((irq, vector)) = self.check_interruption() {
                    self.data_bus.update_timing(self.cpu.cycles());
                    let shutdown_reset = self.data_bus.take_cpu_shutdown_reset_occurred();
                    if let Some(id) = self.dispatch_bus_events(observer) {
                        return RunResult {
                            stop_reason: StopReason::ObserverBreak(id),
                            executed_instructions,
                            executed_cycles: self.cpu.cycles().saturating_sub(start_cycles),
                        };
                    }
                    if shutdown_reset && options.stop_on_cpu_reset {
                        return RunResult {
                            stop_reason: StopReason::CpuReset,
                            executed_instructions,
                            executed_cycles: self.cpu.cycles().saturating_sub(start_cycles),
                        };
                    }
                    if O::WANTS_INTERRUPT {
                        if let Some(id) = observer
                            .on_irq_delivered(&IrqDeliveredEvent { irq, vector })
                            .break_id()
                        {
                            return RunResult {
                                stop_reason: StopReason::ObserverBreak(id),
                                executed_instructions,
                                executed_cycles: self.cpu.cycles().saturating_sub(start_cycles),
                            };
                        }
                    }
                }
            }

            if loop_count.is_multiple_of(2) || limit == ExecutionLimit::SingleStep {
                self.drain_due_input_events(input_events);
            }

            self.cpu.set_trap_toggle(self.cpu.tf() != 0);

            if self.cpu.hltstate() {
                let next_fire_diff = self
                    .data_bus
                    .next_fire_cycle()
                    .saturating_sub(self.cpu.cycles());
                let skip_cycles = match limit {
                    ExecutionLimit::Frame => {
                        self.data_bus.remaining_cycles().min(next_fire_diff).max(1)
                    }
                    ExecutionLimit::Cycles(budget) => {
                        let rem = budget.saturating_sub(elapsed_cycles);
                        rem.min(next_fire_diff).max(1)
                    }
                    ExecutionLimit::SingleStep => 1,
                };
                self.cpu.add_cycles(skip_cycles);
                if O::WANTS_INSTRUCTION {
                    observer.on_hlt_skip(skip_cycles);
                }
                self.data_bus.update_timing(self.cpu.cycles());
                if self.data_bus.has_ready_event() {
                    let callees = self.data_bus.take_callees();
                    self.tick_machine(callees);
                    if let Some(id) = self.dispatch_bus_events(observer) {
                        return RunResult {
                            stop_reason: StopReason::ObserverBreak(id),
                            executed_instructions,
                            executed_cycles: self.cpu.cycles().saturating_sub(start_cycles),
                        };
                    }
                }
                if limit == ExecutionLimit::SingleStep || options.stop_on_halt {
                    return RunResult {
                        stop_reason: StopReason::CpuHalted,
                        executed_instructions,
                        executed_cycles: self.cpu.cycles().saturating_sub(start_cycles),
                    };
                }
                loop_count = loop_count.wrapping_add(1);
                continue;
            }

            // Pre-instruction observation hook (zero side effects if observer breaks here).
            let (pre_cs, pre_ip, pre_phys_pc, pre_cycles) = if O::WANTS_INSTRUCTION {
                let cs = self.cpu.seg_regs(REG_CS);
                let (ip, phys_pc, peek_op) = if let Some(resume) = self.cpu.peek_rep_resume() {
                    (
                        resume.first_ip,
                        self.cpu.phys_pc_at(resume.first_ip),
                        resume.opcode,
                    )
                } else {
                    let ip = self.cpu.ip();
                    let phys_pc = self.cpu.current_phys_pc();
                    let op = self.data_bus.peek_phys_u8(phys_pc);
                    (ip, phys_pc, op)
                };
                let cyc = self.cpu.cycles();
                if let Some(id) = observer
                    .on_instruction_pre(&InstructionEvent {
                        cs,
                        ip,
                        phys_pc,
                        opcode: peek_op,
                        cycles: cyc,
                    })
                    .break_id()
                {
                    return RunResult {
                        stop_reason: StopReason::ObserverBreak(id),
                        executed_instructions,
                        executed_cycles: cyc.saturating_sub(start_cycles),
                    };
                }
                (cs, ip, phys_pc, cyc)
            } else {
                (0, 0, 0, 0)
            };

            let opcode = self.fetch_next_opcode();

            if !self.cpu.is_faulted() {
                self.exec_opcode(opcode);
            }
            if self.data_bus.take_pc98_sasi_bios_trap() {
                let ss = self.cpu.seg_regs(REG_SS);
                let bp = self.cpu.reg16(REG_BP);
                self.data_bus.exec_pc98_sasi_bios(ss, bp);
            }
            let extra_bus_cycles = self.data_bus.take_pending_bus_cycles();
            if extra_bus_cycles > 0 {
                self.cpu.add_cycles(extra_bus_cycles);
            }
            self.data_bus.update_timing(self.cpu.cycles());
            executed_instructions += 1;

            let mut break_id = self.dispatch_bus_events(observer);

            if O::WANTS_INSTRUCTION {
                let total_cycles = self.cpu.cycles();
                let post_break = observer
                    .on_instruction_post(&InstructionPostEvent {
                        cs: pre_cs,
                        ip: pre_ip,
                        phys_pc: pre_phys_pc,
                        opcode,
                        cycles: total_cycles.saturating_sub(pre_cycles),
                        total_cycles,
                    })
                    .break_id();
                if break_id.is_none() {
                    break_id = post_break;
                }
            }

            if self.data_bus.has_ready_event() {
                let callees = self.data_bus.take_callees();
                self.tick_machine(callees);
                let tick_break = self.dispatch_bus_events(observer);
                if break_id.is_none() {
                    break_id = tick_break;
                }
            }

            let shutdown_reset = self.data_bus.take_cpu_shutdown_reset_occurred();

            if let Some(id) = break_id {
                return RunResult {
                    stop_reason: StopReason::ObserverBreak(id),
                    executed_instructions,
                    executed_cycles: self.cpu.cycles().saturating_sub(start_cycles),
                };
            }

            if shutdown_reset && options.stop_on_cpu_reset {
                return RunResult {
                    stop_reason: StopReason::CpuReset,
                    executed_instructions,
                    executed_cycles: self.cpu.cycles().saturating_sub(start_cycles),
                };
            }

            loop_count = loop_count.wrapping_add(1);
        }
    }

    #[inline]
    fn dispatch_bus_events<O: ExecutionObserver>(&mut self, observer: &mut O) -> Option<u32> {
        if observer_bus_mask::<O>() == 0 || !self.data_bus.has_observed_events() {
            return None;
        }
        let events = self.data_bus.take_observed_events();
        let mut break_id: Option<u32> = None;
        for evt in &events {
            let ctrl = match evt {
                BusEvent::Memory(e) if O::WANTS_MEMORY => observer.on_memory_access(e),
                BusEvent::Io(e) if O::WANTS_IO => observer.on_io_access(e),
                BusEvent::IrqRaised(e) if O::WANTS_INTERRUPT => observer.on_irq_raised(e),
                BusEvent::SoftwareInt(e) if O::WANTS_INTERRUPT => observer.on_software_int(e),
                BusEvent::Dma(e) if O::WANTS_DMA => observer.on_dma_transfer(e),
                _ => continue,
            };
            if let Some(id) = ctrl.break_id() {
                break_id = Some(id);
                break;
            }
        }
        self.data_bus.restore_observed_events_buf(events);
        break_id
    }

    fn drain_due_input_events(&mut self, input_events: &mut VecDeque<EmuInputEvent>) {
        while let Some(evt) = input_events.front() {
            match evt.kind {
                EmuInputKind::Key => {
                    if self.cpu.cycles() < evt.fire_cycle {
                        break;
                    }
                    let evt = input_events.pop_front().unwrap();
                    self.data_bus.pc98_key_event(evt.scan_code, evt.pressed);
                }
                EmuInputKind::MouseMove => {
                    let evt = input_events.pop_front().unwrap();
                    self.data_bus.pc98_mouse_move_event(evt.x_rel, evt.y_rel);
                }
                EmuInputKind::MouseLeft | EmuInputKind::MouseRight => {
                    let evt = input_events.pop_front().unwrap();
                    self.data_bus
                        .pc98_mouse_button_event(evt.kind == EmuInputKind::MouseLeft, evt.pressed);
                }
                _ => {
                    input_events.pop_front();
                }
            }
        }
    }

    fn fetch_next_opcode(&mut self) -> u8 {
        if let Some(resume) = self.cpu.take_rep_resume() {
            self.cpu.begin_rep_continuation(resume);
            return resume.opcode;
        }
        self.cpu.begin_instruction();
        self.cpu.refill_prefetch(&mut self.data_bus);

        const MAX_PREFIXES_V30: u8 = 16;
        let mut fetched_op = 0u8;
        let mut prefix_count: u8 = 0;
        loop {
            let b = self.cpu.fetch_code_u8(&mut self.data_bus);
            if self.cpu.is_faulted() {
                break;
            }
            match b {
                0x2E => self.cpu.x2E(),
                0x3E => self.cpu.x3E(),
                0x26 => self.cpu.x26(),
                0x36 => self.cpu.x36(),
                0xF3 => self.cpu.xF3(),
                0xF2 => self.cpu.xF2(),
                0x64 if !self.cpu.is_i286() => self.cpu.x64(),
                0x65 if !self.cpu.is_i286() => self.cpu.x65(),
                0xF0 => {
                    self.cpu.xF0(&mut self.data_bus);
                    if self.cpu.is_faulted() {
                        break;
                    }
                }
                _ => {
                    fetched_op = b;
                    break;
                }
            }
            prefix_count += 1;
            if !self.cpu.is_i286() && prefix_count >= MAX_PREFIXES_V30 {
                fetched_op = 0x90;
                break;
            }
        }
        self.cpu.set_current_opcode(fetched_op);
        fetched_op
    }

    /// Non-generic 256-opcode dispatch table (shared across all `ExecutionObserver` instantiations).
    fn exec_opcode(&mut self, opcode: u8) {
        match opcode {
            0x0 => self.cpu.x00(&mut self.data_bus),
            0x1 => self.cpu.x01(&mut self.data_bus),
            0x2 => self.cpu.x02(&mut self.data_bus),
            0x3 => self.cpu.x03(&mut self.data_bus),
            0x4 => self.cpu.x04(&mut self.data_bus),
            0x5 => self.cpu.x05(&mut self.data_bus),
            0x6 => self.cpu.x06(&mut self.data_bus),
            0x7 => self.cpu.x07(&mut self.data_bus),
            0x8 => self.cpu.x08(&mut self.data_bus),
            0x9 => self.cpu.x09(&mut self.data_bus),
            0xA => self.cpu.x0A(&mut self.data_bus),
            0xB => self.cpu.x0B(&mut self.data_bus),
            0xC => self.cpu.x0C(&mut self.data_bus),
            0xD => self.cpu.x0D(&mut self.data_bus),
            0xE => self.cpu.x0E(&mut self.data_bus),
            0x0F => self.cpu.x0F(&mut self.data_bus),
            0x10 => self.cpu.x10(&mut self.data_bus),
            0x11 => self.cpu.x11(&mut self.data_bus),
            0x12 => self.cpu.x12(&mut self.data_bus),
            0x13 => self.cpu.x13(&mut self.data_bus),
            0x14 => self.cpu.x14(&mut self.data_bus),
            0x15 => self.cpu.x15(&mut self.data_bus),
            0x16 => self.cpu.x16(&mut self.data_bus),
            0x17 => self.cpu.x17(&mut self.data_bus),
            0x18 => self.cpu.x18(&mut self.data_bus),
            0x19 => self.cpu.x19(&mut self.data_bus),
            0x1A => self.cpu.x1A(&mut self.data_bus),
            0x1B => self.cpu.x1B(&mut self.data_bus),
            0x1C => self.cpu.x1C(&mut self.data_bus),
            0x1D => self.cpu.x1D(&mut self.data_bus),
            0x1E => self.cpu.x1E(&mut self.data_bus),
            0x1F => self.cpu.x1F(&mut self.data_bus),
            0x20 => self.cpu.x20(&mut self.data_bus),
            0x21 => self.cpu.x21(&mut self.data_bus),
            0x22 => self.cpu.x22(&mut self.data_bus),
            0x23 => self.cpu.x23(&mut self.data_bus),
            0x24 => self.cpu.x24(&mut self.data_bus),
            0x25 => self.cpu.x25(&mut self.data_bus),
            0x27 => self.cpu.x27(),
            0x28 => self.cpu.x28(&mut self.data_bus),
            0x29 => self.cpu.x29(&mut self.data_bus),
            0x2A => self.cpu.x2A(&mut self.data_bus),
            0x2B => self.cpu.x2B(&mut self.data_bus),
            0x2C => self.cpu.x2C(&mut self.data_bus),
            0x2D => self.cpu.x2D(&mut self.data_bus),
            0x2F => self.cpu.x2F(),
            0x30 => self.cpu.x30(&mut self.data_bus),
            0x31 => self.cpu.x31(&mut self.data_bus),
            0x32 => self.cpu.x32(&mut self.data_bus),
            0x33 => self.cpu.x33(&mut self.data_bus),
            0x34 => self.cpu.x34(&mut self.data_bus),
            0x35 => self.cpu.x35(&mut self.data_bus),
            0x37 => self.cpu.x37(),
            0x38 => self.cpu.x38(&mut self.data_bus),
            0x39 => self.cpu.x39(&mut self.data_bus),
            0x3A => self.cpu.x3A(&mut self.data_bus),
            0x3B => self.cpu.x3B(&mut self.data_bus),
            0x3C => self.cpu.x3C(&mut self.data_bus),
            0x3D => self.cpu.x3D(&mut self.data_bus),
            0x3F => self.cpu.x3F(),

            0x40..=0x47 => self.cpu.inc_reg16((opcode - 0x40) as usize),
            0x48..=0x4F => self.cpu.dec_reg16((opcode - 0x48) as usize),
            0x50..=0x57 => self
                .cpu
                .push_reg16(&mut self.data_bus, (opcode - 0x50) as usize),
            0x58..=0x5F => self
                .cpu
                .pop_reg16(&mut self.data_bus, (opcode - 0x58) as usize),
            0x91..=0x97 => self.cpu.xchg_ax_reg16((opcode - 0x90) as usize),
            0xB0..=0xB7 => self.cpu.mov_reg8_imm(
                &mut self.data_bus,
                BYTE_REG_TABLE[(opcode - 0xB0) as usize] as usize,
            ),
            0xB8..=0xBF => self
                .cpu
                .mov_reg16_imm(&mut self.data_bus, (opcode - 0xB8) as usize),
            0x60 => self.cpu.x60(&mut self.data_bus),
            0x61 => self.cpu.x61(&mut self.data_bus),
            0x62 => self.cpu.x62(&mut self.data_bus),
            0x63 => {
                if self.cpu.is_i286() {
                    self.cpu.x63_arpl(&mut self.data_bus);
                } else {
                    self.cpu.add_cycles(2);
                }
            }
            0x64 | 0x65 | 0x66 | 0x67 | 0xF1 => {
                if self.cpu.is_i286() {
                    self.cpu.raise_fault(&mut self.data_bus, CpuFault::ud());
                } else {
                    #[cfg(debug_assertions)]
                    if LOGGING_ENABLED.load(Ordering::Relaxed) {
                        log::warn!(
                            "V30 undefined opcode {:02X}h at {:04X}:{:04X}",
                            opcode,
                            self.cpu.seg_regs(REG_CS),
                            self.cpu.first_ip()
                        );
                    }
                    self.cpu.add_cycles(2);
                }
            }
            0x68 => self.cpu.x68(&mut self.data_bus),
            0x69 => self.cpu.x69(&mut self.data_bus),
            0x6A => self.cpu.x6A(&mut self.data_bus),
            0x6B => self.cpu.x6B(&mut self.data_bus),
            0x6C => self.cpu.x6C(&mut self.data_bus),
            0x6D => self.cpu.x6D(&mut self.data_bus),
            0x6E => self.cpu.x6E(&mut self.data_bus),
            0x6F => self.cpu.x6F(&mut self.data_bus),
            0x70 => self.cpu.x70(&mut self.data_bus),
            0x71 => self.cpu.x71(&mut self.data_bus),
            0x72 => self.cpu.x72(&mut self.data_bus),
            0x73 => self.cpu.x73(&mut self.data_bus),
            0x74 => self.cpu.x74(&mut self.data_bus),
            0x75 => self.cpu.x75(&mut self.data_bus),
            0x76 => self.cpu.x76(&mut self.data_bus),
            0x77 => self.cpu.x77(&mut self.data_bus),
            0x78 => self.cpu.x78(&mut self.data_bus),
            0x79 => self.cpu.x79(&mut self.data_bus),
            0x7A => self.cpu.x7A(&mut self.data_bus),
            0x7B => self.cpu.x7B(&mut self.data_bus),
            0x7C => self.cpu.x7C(&mut self.data_bus),
            0x7D => self.cpu.x7D(&mut self.data_bus),
            0x7E => self.cpu.x7E(&mut self.data_bus),
            0x7F => self.cpu.x7F(&mut self.data_bus),
            0x80 | 0x82 => self.cpu.x8082(&mut self.data_bus),
            0x81 => self.cpu.x81(&mut self.data_bus),
            0x83 => self.cpu.x83(&mut self.data_bus),
            0x84 => self.cpu.x84(&mut self.data_bus),
            0x85 => self.cpu.x85(&mut self.data_bus),
            0x86 => self.cpu.x86(&mut self.data_bus),
            0x87 => self.cpu.x87(&mut self.data_bus),
            0x88 => self.cpu.x88(&mut self.data_bus),
            0x89 => self.cpu.x89(&mut self.data_bus),
            0x8A => self.cpu.x8A(&mut self.data_bus),
            0x8B => self.cpu.x8B(&mut self.data_bus),
            0x8C => self.cpu.x8C(&mut self.data_bus),
            0x8D => self.cpu.x8D(&mut self.data_bus),
            0x8E => self.cpu.x8E(&mut self.data_bus),
            0x8F => self.cpu.x8F(&mut self.data_bus),
            0x90 => self.cpu.x90(),
            0x98 => self.cpu.x98(),
            0x99 => self.cpu.x99(),
            0x9A => self.cpu.x9A(&mut self.data_bus),
            0x9B => self.cpu.x9B(&mut self.data_bus),
            0x9C => self.cpu.x9C(&mut self.data_bus),
            0x9D => self.cpu.x9D(&mut self.data_bus),
            0x9E => self.cpu.x9E(),
            0x9F => self.cpu.x9F(),
            0xA0 => self.cpu.xA0(&mut self.data_bus),
            0xA1 => self.cpu.xA1(&mut self.data_bus),
            0xA2 => self.cpu.xA2(&mut self.data_bus),
            0xA3 => self.cpu.xA3(&mut self.data_bus),
            0xA4 => self.cpu.xA4(&mut self.data_bus),
            0xA5 => self.cpu.xA5(&mut self.data_bus),
            0xA6 => self.cpu.xA6(&mut self.data_bus),
            0xA7 => self.cpu.xA7(&mut self.data_bus),
            0xA8 => self.cpu.xA8(&mut self.data_bus),
            0xA9 => self.cpu.xA9(&mut self.data_bus),
            0xAA => self.cpu.xAA(&mut self.data_bus),
            0xAB => self.cpu.xAB(&mut self.data_bus),
            0xAC => self.cpu.xAC(&mut self.data_bus),
            0xAD => self.cpu.xAD(&mut self.data_bus),
            0xAE => self.cpu.xAE(&mut self.data_bus),
            0xAF => self.cpu.xAF(&mut self.data_bus),
            0xC0 => self.cpu.xC0(&mut self.data_bus),
            0xC1 => self.cpu.xC1(&mut self.data_bus),
            0xC2 => self.cpu.xC2(&mut self.data_bus),
            0xC3 => self.cpu.xC3(&mut self.data_bus),
            0xC4 => self.cpu.xC4(&mut self.data_bus),
            0xC5 => self.cpu.xC5(&mut self.data_bus),
            0xC6 => self.cpu.xC6(&mut self.data_bus),
            0xC7 => self.cpu.xC7(&mut self.data_bus),
            0xC8 => self.cpu.xC8(&mut self.data_bus),
            0xC9 => self.cpu.xC9(&mut self.data_bus),
            0xCA => self.cpu.xCA(&mut self.data_bus),
            0xCB => self.cpu.xCB(&mut self.data_bus),
            0xCC => self.cpu.xCC(&mut self.data_bus),
            0xCD => self.cpu.xCD(&mut self.data_bus),
            0xCE => self.cpu.xCE(&mut self.data_bus),
            0xCF => self.cpu.xCF(&mut self.data_bus),
            0xD0 => self.cpu.xD0(&mut self.data_bus),
            0xD1 => self.cpu.xD1(&mut self.data_bus),
            0xD2 => self.cpu.xD2(&mut self.data_bus),
            0xD3 => self.cpu.xD3(&mut self.data_bus),
            0xD4 => self.cpu.xD4(&mut self.data_bus),
            0xD5 => self.cpu.xD5(&mut self.data_bus),
            0xD6 => self.cpu.xD6(&mut self.data_bus),
            0xD7 => self.cpu.xD7(&mut self.data_bus),
            0xD8..=0xDF => self.cpu.xD8_DF(&mut self.data_bus),
            0xE0 => self.cpu.xE0(&mut self.data_bus),
            0xE1 => self.cpu.xE1(&mut self.data_bus),
            0xE2 => self.cpu.xE2(&mut self.data_bus),
            0xE3 => self.cpu.xE3(&mut self.data_bus),
            0xE4 => self.cpu.xE4(&mut self.data_bus),
            0xE5 => self.cpu.xE5(&mut self.data_bus),
            0xE6 => self.cpu.xE6(&mut self.data_bus),
            0xE7 => self.cpu.xE7(&mut self.data_bus),
            0xE8 => self.cpu.xE8(&mut self.data_bus),
            0xE9 => self.cpu.xE9(&mut self.data_bus),
            0xEA => self.cpu.xEA(&mut self.data_bus),
            0xEB => self.cpu.xEB(&mut self.data_bus),
            0xEC => self.cpu.xEC(&mut self.data_bus),
            0xED => self.cpu.xED(&mut self.data_bus),
            0xEE => self.cpu.xEE(&mut self.data_bus),
            0xEF => self.cpu.xEF(&mut self.data_bus),
            0xF4 => self.cpu.xF4(&mut self.data_bus),
            0xF5 => self.cpu.xF5(),
            0xF6 => self.cpu.xF6(&mut self.data_bus),
            0xF7 => self.cpu.xF7(&mut self.data_bus),
            0xF8 => self.cpu.xF8(),
            0xF9 => self.cpu.xF9(),
            0xFA => self.cpu.xFA(&mut self.data_bus),
            0xFB => self.cpu.xFB(&mut self.data_bus),
            0xFC => self.cpu.xFC(),
            0xFD => self.cpu.xFD(),
            0xFE => self.cpu.xFE(&mut self.data_bus),
            0xFF => self.cpu.xFF(&mut self.data_bus),
            _ => {
                if self.cpu.is_i286() {
                    self.cpu.raise_fault(&mut self.data_bus, CpuFault::ud());
                } else {
                    self.cpu.add_cycles(2);
                    #[cfg(debug_assertions)]
                    if LOGGING_ENABLED.load(Ordering::Relaxed) {
                        log::warn!(
                            "V30 unhandled opcode {:02X}h at {:04X}:{:04X}",
                            opcode,
                            self.cpu.seg_regs(REG_CS),
                            self.cpu.first_ip()
                        );
                    }
                }
            }
        }
    }

    fn tick_machine(&mut self, callees: Vec<TimerCalleeId>) {
        if callees.is_empty() {
            return;
        }
        for callee in callees {
            match callee {
                TimerCalleeId::I8253 => {
                    let res = self.data_bus.pit8253_tick();
                    if let Some(irq) = res.i8259_irq {
                        self.data_bus.pic8259_doirq(irq);
                    }
                }
                TimerCalleeId::Pc98Vsync => {
                    self.data_bus.pc98_vsync_tick();
                }
                TimerCalleeId::Pc98FdcInt => {
                    self.data_bus.pc98_fdc_int_tick();
                }
                TimerCalleeId::Pc98SasiInt => {
                    self.data_bus.pc98_sasi_int_tick();
                }
                TimerCalleeId::Pc98Kbd => {
                    self.data_bus.pc98_kbd_tick();
                }
                TimerCalleeId::Pc98Mouse => {
                    self.data_bus.pc98_mouse_tick();
                }
                TimerCalleeId::Pc98OpnaTimerA => {
                    self.data_bus.pc98_opna_timer_a_tick();
                }
                TimerCalleeId::Pc98OpnaTimerB => {
                    self.data_bus.pc98_opna_timer_b_tick();
                }
                TimerCalleeId::Pc98Pcm86Irq => {
                    self.data_bus.pc98_pcm86_irq_tick();
                }
                TimerCalleeId::Pc98Mpu98ii => {
                    self.data_bus.pc98_mpu98ii_tick();
                }
            }
        }
    }

    fn check_interruption(&mut self) -> Option<(u8, u8)> {
        if !self.cpu.trap_toggle() && self.cpu.ifl() != 0 {
            if let Some((irq, nextintr)) = self.data_bus.pic8259_nextintr_with_irq() {
                self.cpu
                    .deliver_hardware_int(&mut self.data_bus, nextintr, true);
                return Some((irq, nextintr));
            }
        }
        None
    }
}
