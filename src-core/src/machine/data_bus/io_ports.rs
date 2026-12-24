// SPDX-License-Identifier: GPL-2.0-or-later

use super::DataBus;
use crate::machine::{
    cbus::{CbusAction, CbusIoCtx, CbusSlotId},
    modules::{
        audio::{
            pc98_mpu98ii::Mpu98iiAction,
            pc98_sound86::{Sound86Action, TimerUpdate},
            pcspeaker::{PC_SPEAKER_GATE_TIMER2, PC_SPEAKER_USE_TIMER2},
        },
        input::{pc98_kbd::Pc98KbdAction, pc98_mouse::Pc98Mouse},
    },
    observer::{BusEvent, IoAccessEvent, IoTarget, OBS_IO},
    ports::PortsCalleeId,
};

impl DataBus {
    pub fn read_port_u8(&mut self, portnum: u16) -> u8 {
        let callee = self.ports.callee_id_r8(portnum);
        self.pending_bus_cycles = self
            .pending_bus_cycles
            .saturating_add(self.io_wait_cycles(portnum, false, callee));
        let val = self.read_port_u8_inner(portnum);
        if (self.observe_mask & OBS_IO) != 0 {
            self.observed_events.push(BusEvent::Io(IoAccessEvent {
                port: portnum,
                width: 1,
                value: val as u16,
                is_write: false,
                target: Self::classify_io_target(callee),
            }));
        }
        val
    }

    pub fn read_port_u16(&mut self, portnum: u16) -> u16 {
        let callee = self.ports.callee_id_r8(portnum);
        if let Some(PortsCalleeId::Pc98CbusRead(slot)) = callee {
            let ctx = self.cbus_io_ctx();
            if let Some((val, action)) = self.cbus.read_io16(slot, portnum, ctx) {
                self.pending_bus_cycles = self
                    .pending_bus_cycles
                    .saturating_add(self.io_wait_cycles(portnum, false, callee));
                if (self.observe_mask & OBS_IO) != 0 {
                    self.observed_events.push(BusEvent::Io(IoAccessEvent {
                        port: portnum,
                        width: 2,
                        value: val,
                        is_write: false,
                        target: IoTarget::Cbus(slot.0),
                    }));
                }
                self.apply_cbus_action(slot, action);
                return val;
            }
        }
        let lo = self.read_port_u8(portnum) as u16;
        lo | ((self.read_port_u8(portnum.wrapping_add(1)) as u16) << 8)
    }

    pub fn write_port_u8(&mut self, portnum: u16, value: u8) {
        let callee = self.ports.callee_id_w8(portnum);
        self.pending_bus_cycles = self
            .pending_bus_cycles
            .saturating_add(self.io_wait_cycles(portnum, true, callee));
        if (self.observe_mask & OBS_IO) != 0 {
            self.observed_events.push(BusEvent::Io(IoAccessEvent {
                port: portnum,
                width: 1,
                value: value as u16,
                is_write: true,
                target: Self::classify_io_target(callee),
            }));
        }
        if let Some(id) = callee {
            match id {
                PortsCalleeId::Pc98PicWrite => {
                    self.pic_pc98.write(portnum, value);
                }
                PortsCalleeId::Pc98PitWrite => {
                    let cpu_cycles = self.timing.cycles();
                    let res = self.pit8253.write(portnum, value, cpu_cycles);
                    if res.clear_irq0 {
                        self.pic_pc98.clear_irq(0);
                    }
                    self.pcspeaker.add_transitions(&res.transitions);
                    self.accumulate_pit_elapsed_samples(cpu_cycles);
                    self.reschedule_pit_ch0();
                }
                PortsCalleeId::Pc98DmacWritePort => {
                    self.i8237.write_port(portnum, value);
                    self.pump_pc98_fdc_dma();
                    self.pump_pc98_sasi_dma();
                }
                PortsCalleeId::Pc98DmacWritePage => {
                    self.i8237.write_page(portnum, value);
                }
                PortsCalleeId::Pc98DmacWriteBound => {
                    self.i8237.write_bound(value);
                }
                PortsCalleeId::Pc98SysPortWrite => {
                    let was_muted = self.sysport_pc98.beep_muted();
                    self.sysport_pc98.write_port(portnum, value);
                    let is_muted = self.sysport_pc98.beep_muted();
                    if was_muted != is_muted {
                        self.sync_pc98_beep_gate(!is_muted);
                    }
                }
                PortsCalleeId::Pc98PrinterWrite => {
                    self.printer_pc98.write_port(portnum, value);
                }
                PortsCalleeId::Pc98RtcWrite => {
                    self.upd4990
                        .write_port(value, self.timing.cycles(), self.timing.freq());
                }
                PortsCalleeId::Pc98NmiWrite => {
                    self.pc98_sys.nmi.write(portnum, value);
                }
                PortsCalleeId::Pc98CpuCtrlWrite => {
                    self.pc98_sys.cpu_ctrl.write(portnum, value);
                    self.mem_map
                        .set_a20_enabled(self.pc98_sys.cpu_ctrl.a20_enabled);
                }
                PortsCalleeId::Pc98DipSwWrite => {
                    self.pc98_sys.dipsw.write(portnum, value);
                    self.pcspeaker
                        .set_volume(Self::pc98_beep_volume(self.pc98_sys.dipsw.beep_vol));
                }
                PortsCalleeId::Pc98NecIoWrite => {
                    let action = self.pc98_sys.necio.write(portnum, value);
                    if let Some(itf_bank) = action.itf_bank {
                        self.mem_map.set_itf_bank(itf_bank);
                    }
                    if let Some(dma_1mb) = action.dma_1mb_boundary {
                        self.i8237.set_1mb_boundary(dma_1mb);
                    }
                    if let Some(hole) = action.mem_hole_15m {
                        self.mem_map.set_mem_hole_15m(hole);
                    }
                    if let Some(bank) = action.bank_80000 {
                        self.mem_map.set_bank_80000(bank);
                    }
                    if let Some(bank) = action.bank_a0000 {
                        self.mem_map.set_bank_a0000(bank);
                    }
                }
                PortsCalleeId::Pc98ArticWrite => {
                    self.pc98_sys.artic.write(portnum, value);
                }
                PortsCalleeId::Pc98GdcWrite => {
                    let eff = self.pc98_video.write_gdc_port(
                        portnum,
                        value,
                        self.timing.cycles(),
                        self.timing.freq(),
                    );
                    if let Some(analog_16color) = eff.analog_16color {
                        self.mem_map.set_analog_16color(analog_16color);
                    }
                    if let Some(msw_accessable) = eff.msw_accessable {
                        self.mem_map.set_msw_accessable(msw_accessable);
                    }
                    if eff.timing_changed {
                        self.reschedule_pc98_vsync();
                    }
                }
                PortsCalleeId::Pc98GrcgWrite => {
                    self.pc98_video.write_grcg_port(portnum, value);
                }
                PortsCalleeId::Pc98EgcWrite => {
                    self.pc98_video.write_egc_port_u8(portnum, value);
                }
                PortsCalleeId::Pc98CrtcWrite => {
                    self.pc98_video.write_crtc_port(portnum, value);
                }
                PortsCalleeId::Pc98CgRomWrite => {
                    self.pc98_video.write_cgrom_port(portnum, value);
                }
                PortsCalleeId::Pc98KbdWrite => {
                    let action = self.pc98_kbd.write_port(portnum, value);
                    self.apply_pc98_kbd_action(action);
                }
                PortsCalleeId::Pc98MouseWrite => {
                    let action = self.pc98_mouse.write_port(
                        portnum,
                        value,
                        self.timing.cycles(),
                        self.timing.freq(),
                    );
                    if action.raise_irq13 {
                        self.raise_irq(Pc98Mouse::IRQ_NUMBER);
                    }
                    if let Some(hz) = action.set_irq_hz {
                        if let Some(id) = self.pc98_mouse_timer_id {
                            self.timing.update_interval_freq(id, hz as f64);
                        }
                    }
                }
                PortsCalleeId::Pc98Rs232cStubWrite => {
                    self.pc98_sys.stubs.write_rs232c(portnum, value);
                }
                PortsCalleeId::Pc98FdcWrite => {
                    self.pc98_fdc.write_port(portnum, value);
                    self.pump_pc98_fdc_dma();
                }
                PortsCalleeId::Pc98CbusWrite(slot) => {
                    let ctx = self.cbus_io_ctx();
                    let action = self.cbus.write_io8(slot, portnum, value, ctx);
                    self.apply_cbus_action(slot, action);
                }
                _ => {}
            }
        }
    }

    pub fn write_port_u16(&mut self, portnum: u16, value: u16) {
        let callee = self.ports.callee_id_w8(portnum);
        if let Some(PortsCalleeId::Pc98CbusWrite(slot)) = callee {
            let ctx = self.cbus_io_ctx();
            if let Some(action) = self.cbus.write_io16(slot, portnum, value, ctx) {
                self.pending_bus_cycles = self
                    .pending_bus_cycles
                    .saturating_add(self.io_wait_cycles(portnum, true, callee));
                if (self.observe_mask & OBS_IO) != 0 {
                    self.observed_events.push(BusEvent::Io(IoAccessEvent {
                        port: portnum,
                        width: 2,
                        value,
                        is_write: true,
                        target: IoTarget::Cbus(slot.0),
                    }));
                }
                self.apply_cbus_action(slot, action);
                return;
            }
        }
        if (portnum & 0xFFF1) == 0x04A0 {
            self.pending_bus_cycles = self.pending_bus_cycles.saturating_add(self.io_wait_cycles(
                portnum,
                true,
                Some(PortsCalleeId::Pc98EgcWrite),
            ));
            if (self.observe_mask & OBS_IO) != 0 {
                self.observed_events.push(BusEvent::Io(IoAccessEvent {
                    port: portnum,
                    width: 2,
                    value,
                    is_write: true,
                    target: IoTarget::Onboard,
                }));
            }
            self.pc98_video.write_egc_port_u16(portnum, value);
            return;
        }
        self.write_port_u8(portnum, value as u8);
        self.write_port_u8(portnum.wrapping_add(1), (value >> 8) as u8);
    }

    #[inline]
    pub(super) fn wait_cycles_for_ns(&self, ns: u64, min_cycles: u64) -> u64 {
        let freq = self.timing.freq();
        if freq == 0 {
            return min_cycles;
        }
        let cycles = ((freq as u128) * (ns as u128)).div_ceil(1_000_000_000) as u64;
        cycles.max(min_cycles)
    }

    pub(super) fn apply_pc98_sound86_action(&mut self, action: Sound86Action) {
        self.apply_pc98_sound86_timer(self.pc98_opna_timer_a_id, action.timer_a);
        self.apply_pc98_sound86_timer(self.pc98_opna_timer_b_id, action.timer_b);
        self.apply_pc98_sound86_timer(self.pc98_pcm86_timer_id, action.pcm86_timer);
        if let Some(irq) = action.clear_irq {
            if self
                .cbus
                .irq_router_mut()
                .deassert(CbusSlotId::SOUND86, irq)
            {
                self.pic_pc98.clear_irq(irq);
            }
        }
        if let Some(irq) = action.raise_irq {
            if self.cbus.irq_router_mut().assert(CbusSlotId::SOUND86, irq) {
                self.raise_irq(irq);
            }
        }
    }

    pub(super) fn apply_pc98_mpu98ii_action(&mut self, action: Mpu98iiAction) {
        self.apply_pc98_sound86_timer(self.pc98_mpu98ii_timer_id, action.timer);
        if let Some(irq) = action.clear_irq {
            if self
                .cbus
                .irq_router_mut()
                .deassert(CbusSlotId::MPU98II, irq)
            {
                self.pic_pc98.clear_irq(irq);
            }
        }
        if let Some(irq) = action.raise_irq {
            if self.cbus.irq_router_mut().assert(CbusSlotId::MPU98II, irq) {
                self.raise_irq(irq);
            }
        }
    }

    pub(super) fn apply_pc98_kbd_action(&mut self, action: Pc98KbdAction) {
        if let Some(id) = self.pc98_kbd_timer_id {
            if action.enable_timer {
                self.timing.enable_timer(id);
            } else if action.disable_timer {
                self.timing.disable_timer(id);
            }
        }
    }

    #[inline]
    pub(super) fn pc98_beep_volume(vol: u8) -> f32 {
        match vol & 0x03 {
            0 => 0.0,
            1 => 0.33,
            2 => 0.67,
            _ => 1.0,
        }
    }

    #[inline]
    fn classify_io_target(callee: Option<PortsCalleeId>) -> IoTarget {
        match callee {
            Some(PortsCalleeId::Pc98CbusRead(slot)) | Some(PortsCalleeId::Pc98CbusWrite(slot)) => {
                IoTarget::Cbus(slot.0)
            }
            Some(_) => IoTarget::Onboard,
            None => IoTarget::Unmapped,
        }
    }

    #[inline]
    fn cbus_io_ctx(&self) -> CbusIoCtx {
        CbusIoCtx {
            cpu_cycles: self.timing.cycles(),
            cpu_freq: self.timing.freq(),
        }
    }

    fn read_port_u8_inner(&mut self, portnum: u16) -> u8 {
        if let Some(id) = self.ports.callee_id_r8(portnum) {
            match id {
                PortsCalleeId::Pc98PicRead => return self.pic_pc98.read(portnum),
                PortsCalleeId::Pc98PitRead => {
                    return self.pit8253.read(portnum, self.timing.cycles());
                }
                PortsCalleeId::Pc98DmacReadPort => return self.i8237.read_port(portnum),
                PortsCalleeId::Pc98DmacReadPage => return self.i8237.read_page(portnum),
                PortsCalleeId::Pc98SysPortRead => {
                    return self.sysport_pc98.read_port(
                        portnum,
                        &self.pc98_sys.dipsw.sw,
                        self.upd4990.cdat(),
                        self.pc98_sys.stubs.rs232c_stat(),
                    );
                }
                PortsCalleeId::Pc98PrinterRead => {
                    return self
                        .printer_pc98
                        .read_port(portnum, &self.pc98_sys.dipsw.sw);
                }
                PortsCalleeId::Pc98CpuCtrlRead => {
                    return self
                        .pc98_sys
                        .cpu_ctrl
                        .read(portnum, self.pc98_sys.nmi.enabled);
                }
                PortsCalleeId::Pc98DipSwRead => return self.pc98_sys.dipsw.read(portnum),
                PortsCalleeId::Pc98NecIoRead => return self.pc98_sys.necio.read(portnum),
                PortsCalleeId::Pc98ArticRead => {
                    return self.pc98_sys.artic.read(
                        portnum,
                        self.timing.cycles(),
                        self.timing.freq(),
                    );
                }
                PortsCalleeId::Pc98GdcRead => {
                    return self.pc98_video.read_gdc_port(
                        portnum,
                        self.timing.cycles(),
                        self.timing.freq(),
                    );
                }
                PortsCalleeId::Pc98GrcgRead => return self.pc98_video.read_grcg_port(portnum),
                PortsCalleeId::Pc98CgRomRead => return self.pc98_video.read_cgrom_port(portnum),
                PortsCalleeId::Pc98KbdRead => {
                    let (val, clear_irq1) = self.pc98_kbd.read_port(portnum);
                    if clear_irq1 {
                        self.pic_pc98.clear_irq(1);
                    }
                    return val;
                }
                PortsCalleeId::Pc98MouseRead => {
                    return self.pc98_mouse.read_port(
                        portnum,
                        self.timing.cycles(),
                        self.timing.freq(),
                        &self.pc98_sys.dipsw.sw,
                    );
                }
                PortsCalleeId::Pc98Rs232cStubRead => {
                    return self.pc98_sys.stubs.read_rs232c(portnum);
                }
                PortsCalleeId::Pc98FdcRead => {
                    return self.pc98_fdc.read_port(portnum, self.pc98_sys.dipsw.sw[0]);
                }
                PortsCalleeId::Pc98CbusRead(slot) => {
                    let ctx = self.cbus_io_ctx();
                    let (val, action) = self.cbus.read_io8(slot, portnum, ctx);
                    self.apply_cbus_action(slot, action);
                    return val;
                }
                _ => {}
            }
        }
        0xFF
    }

    /// Computes I/O wait cycles for an 8-bit or native 16-bit port access.
    #[inline]
    fn io_wait_cycles(&self, portnum: u16, is_write: bool, callee: Option<PortsCalleeId>) -> u64 {
        if !self.io_wait_enabled {
            return 0;
        }
        // PC-9801 dedicated ~0.6us hardware wait port (`OUT 5Fh, AL`)
        if is_write && portnum == 0x005F {
            return self.wait_cycles_for_ns(600, 1);
        }
        match callee {
            // C-Bus expansion slot (~0.6us external bus cycle, minimum 4 cycles)
            Some(PortsCalleeId::Pc98CbusRead(_)) | Some(PortsCalleeId::Pc98CbusWrite(_)) => {
                self.wait_cycles_for_ns(600, 4)
            }
            // Fast CPU/A20/ITF/memory-bank control ports
            Some(PortsCalleeId::Pc98CpuCtrlRead)
            | Some(PortsCalleeId::Pc98CpuCtrlWrite)
            | Some(PortsCalleeId::Pc98NecIoRead)
            | Some(PortsCalleeId::Pc98NecIoWrite) => self.wait_cycles_for_ns(200, 1),
            // Onboard peripheral chips and unmapped I/O port probes
            Some(_) | None => self.wait_cycles_for_ns(400, 2),
        }
    }

    fn apply_pc98_sound86_timer(&mut self, timer_id: Option<u32>, upd: TimerUpdate) {
        let Some(id) = timer_id else {
            return;
        };
        match upd {
            TimerUpdate::None => {}
            TimerUpdate::Start(cycles) => {
                self.timing.update_interval(id, cycles.max(1));
                self.timing.enable_timer(id);
            }
            TimerUpdate::SetInterval(cycles) => {
                self.timing.update_interval(id, cycles.max(1));
            }
            TimerUpdate::Stop => {
                self.timing.disable_timer(id);
            }
        }
    }

    fn sync_pc98_beep_gate(&mut self, enabled: bool) {
        let cycles = self.timing.cycles();
        let pre_transitions = self.pit8253.sync_pit2_to(cycles);
        self.pcspeaker.add_transitions(&pre_transitions);
        self.accumulate_pit_elapsed_samples(cycles);

        self.pcspeaker.select_gate(PC_SPEAKER_USE_TIMER2);
        self.pcspeaker.set_gate_state(PC_SPEAKER_GATE_TIMER2, 1);
        let gate_val = if enabled { 1 } else { 0 };
        self.pcspeaker
            .record_direct_event(cycles, gate_val, enabled);
    }

    fn apply_cbus_action(&mut self, slot: CbusSlotId, action: CbusAction) {
        if let Some(sound_action) = action.sound86 {
            self.apply_pc98_sound86_action(sound_action);
        }
        if action.mpu98ii_timer != TimerUpdate::None {
            self.apply_pc98_sound86_timer(self.pc98_mpu98ii_timer_id, action.mpu98ii_timer);
        }
        if let Some(irq) = action.deassert_irq {
            if self.cbus.irq_router_mut().deassert(slot, irq) {
                self.pic_pc98.clear_irq(irq);
            }
        }
        if let Some(irq) = action.assert_irq {
            if self.cbus.irq_router_mut().assert(slot, irq) {
                self.raise_irq(irq);
            }
        }
        if action.pump_sasi_dma {
            self.pump_pc98_sasi_dma();
        } else if action.sync_sasi_dma {
            self.sync_pc98_sasi_dreq_and_irq();
        }
    }
}
