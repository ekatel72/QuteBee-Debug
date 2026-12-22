// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust and modified from XTulator (`XTulator/machine.c`, `memory.c`, `ports.c`).
// Original work: Copyright (C) 2020 Mike Chambers (GPL-2.0-or-later).

mod dma;
mod inspection;
mod io_ports;

use crate::{
    machine::{
        cbus::{CbusDevice, CbusManager, CbusSlotId, CbusSlotInfo},
        chipset::{
            i8237::I8237A,
            i8255::{Pc98Printer8255, Pc98SysPort8255},
            pc98_sys::{
                Pc98Artic, Pc98CpuCtrl, Pc98NecIo, Pc98Nmi, Pc98P3Stubs, Pc98SystemIo,
                PC98_DEFAULT_DIPSW,
            },
            pic8259::DualPic8259,
            pit8253::{Pit8253, Pit8253Response},
            upd4990::{RtcClockSource, Upd4990},
        },
        cpu::CpuModel,
        machine_definition::{AudioVolumeConfig, MachineConfig},
        memory_map::MemoryMap,
        modules::{
            audio::{
                pc98_mpu98ii::Mpu98iiStatus,
                pcspeaker::{PcSpeaker, PC_SPEAKER_GATE_TIMER2, PC_SPEAKER_USE_TIMER2},
                sf2_synth::LoadedSoundFont,
            },
            disk::{
                fdc::{FddDriveStatus, Pc98Fdc},
                hdd::{DiskActivityKind, HddImage, SasiDriveStatus},
                sasi::SASI_IRQ,
            },
            input::{pc98_kbd::Pc98Keyboard, pc98_mouse::Pc98Mouse},
            video::{
                pc98_cgrom::Pc98CgRom, pc98_crtc::Pc98Crtc, pc98_egc::Pc98Egc, pc98_gdc::Pc98Gdc,
                pc98_grcg::Pc98Grcg, pc98_video::Pc98Video,
            },
        },
        observer::{BusEvent, IrqEvent, MemoryAccessEvent, SoftwareIntEvent, OBS_INT, OBS_MEM},
        ports::{Ports, PortsCalleeId},
        timing::Timing,
    },
    types::{normalize_ext_mem_kb, TimerCalleeId, PC98_KBD_XFER_HZ, SAMPLE_RATE},
};
use anyhow::Result;
use std::path::PathBuf;

pub struct DataBus {
    mem_map: MemoryMap,
    ports: Ports,
    i8237: I8237A,
    pit8253: Pit8253,
    pcspeaker: PcSpeaker,
    timing: Timing,
    pic_pc98: DualPic8259,
    sysport_pc98: Pc98SysPort8255,
    printer_pc98: Pc98Printer8255,
    upd4990: Upd4990,
    pc98_sys: Pc98SystemIo,
    pc98_video: Pc98Video,
    pc98_pit_timer_id: Option<u32>,
    pc98_vsync_timer_id: Option<u32>,
    io_wait_enabled: bool,
    pending_bus_cycles: u64,
    pc98_fdc: Pc98Fdc,
    pc98_fdc_timer_id: Option<u32>,
    cbus: CbusManager,
    pc98_sasi_timer_id: Option<u32>,
    pc98_kbd: Pc98Keyboard,
    pc98_kbd_timer_id: Option<u32>,
    pc98_mouse: Pc98Mouse,
    pc98_mouse_timer_id: Option<u32>,
    initial_dipsw: [u8; 3],
    pc98_opna_timer_a_id: Option<u32>,
    pc98_opna_timer_b_id: Option<u32>,
    pc98_pcm86_timer_id: Option<u32>,
    pc98_mpu98ii_timer_id: Option<u32>,
    audio_volumes: AudioVolumeConfig,
    last_pit_cpu_cycles: u64,
    observe_mask: u8,
    observed_events: Vec<BusEvent>,
    cpu_shutdown_reset_occurred: bool,
}

impl DataBus {
    pub fn new() -> DataBus {
        DataBus {
            mem_map: MemoryMap::new(),
            ports: Ports::new(),
            i8237: I8237A::new(),
            pit8253: Pit8253::new(),
            pcspeaker: PcSpeaker::new(),
            timing: Timing::new(),
            pic_pc98: DualPic8259::new(),
            sysport_pc98: Pc98SysPort8255::new(),
            printer_pc98: Pc98Printer8255::new(),
            upd4990: Upd4990::new(),
            pc98_sys: Pc98SystemIo::new(PC98_DEFAULT_DIPSW),
            pc98_video: Pc98Video::new(),
            pc98_pit_timer_id: None,
            pc98_vsync_timer_id: None,
            io_wait_enabled: true,
            pending_bus_cycles: 0,
            pc98_fdc: Pc98Fdc::new(),
            pc98_fdc_timer_id: None,
            cbus: CbusManager::new(),
            pc98_sasi_timer_id: None,
            pc98_kbd: Pc98Keyboard::new(),
            pc98_kbd_timer_id: None,
            pc98_mouse: Pc98Mouse::new(),
            pc98_mouse_timer_id: None,
            initial_dipsw: PC98_DEFAULT_DIPSW,
            pc98_opna_timer_a_id: None,
            pc98_opna_timer_b_id: None,
            pc98_pcm86_timer_id: None,
            pc98_mpu98ii_timer_id: None,
            audio_volumes: AudioVolumeConfig::default(),
            last_pit_cpu_cycles: 0,
            observe_mask: 0,
            observed_events: Vec::new(),
            cpu_shutdown_reset_occurred: false,
        }
    }

    pub fn is_itf_bank(&self) -> bool {
        self.mem_map.is_itf_bank()
    }

    pub fn take_cpu_reset_request(&mut self) -> bool {
        self.pc98_sys.cpu_ctrl.take_reset_request()
    }

    pub fn trigger_cpu_shutdown_reset(&mut self) {
        self.pc98_sys.cpu_ctrl.disable_a20();
        self.mem_map.set_a20_enabled(false);
        self.cpu_shutdown_reset_occurred = true;
    }

    pub fn take_cpu_shutdown_reset_occurred(&mut self) -> bool {
        std::mem::take(&mut self.cpu_shutdown_reset_occurred)
    }

    pub fn a20_enabled(&self) -> bool {
        self.mem_map.a20_enabled()
    }

    pub fn set_ext_ram_size(&mut self, bytes: usize) {
        self.mem_map.set_ext_ram_size(bytes);
    }

    pub fn ext_mem_kb(&self) -> u32 {
        self.mem_map.ext_ram_kb()
    }

    pub fn effective_ext_mem_128k_blocks(&self) -> u8 {
        self.mem_map.effective_ext_mem_128k_blocks()
    }

    pub fn pc98_vsync_tick(&mut self) {
        let cycles = self.timing.cycles();
        let freq = self.timing.freq();
        let (raise_irq2, next_cycle) = self.pc98_video.on_vsync_edge(cycles, freq);
        if raise_irq2 {
            self.raise_irq(2);
        }
        if let Some(id) = self.pc98_vsync_timer_id {
            self.timing.schedule_at(id, next_cycle);
        }
    }

    pub fn pc98_fdc_int_tick(&mut self) {
        if let Some(id) = self.pc98_fdc_timer_id {
            self.timing.disable_timer(id);
        }
        let irq = self.pc98_fdc.fire_delayed_irq();
        self.raise_irq(irq);
    }

    pub fn pc98_fdc_insert(
        &mut self,
        drive_num: usize,
        data: Vec<u8>,
        path: Option<PathBuf>,
    ) -> Result<()> {
        self.pc98_fdc.insert_disk(drive_num, data, path)?;
        self.pc98_fdc.notify_media_change(drive_num);
        self.sync_pc98_fdc_dreq_and_irq();
        Ok(())
    }

    pub fn pc98_fdc_insert_with_protect(
        &mut self,
        drive_num: usize,
        data: Vec<u8>,
        path: Option<PathBuf>,
        force_write_protect: bool,
    ) -> Result<()> {
        self.pc98_fdc
            .insert_disk_with_protect(drive_num, data, path, force_write_protect)?;
        self.pc98_fdc.notify_media_change(drive_num);
        self.sync_pc98_fdc_dreq_and_irq();
        Ok(())
    }

    pub fn pc98_fdc_eject(&mut self, drive_num: usize) -> Result<()> {
        self.pc98_fdc.eject_disk(drive_num)?;
        self.pc98_fdc.notify_media_change(drive_num);
        self.sync_pc98_fdc_dreq_and_irq();
        Ok(())
    }

    pub fn pc98_fdc_set_write_protected(
        &mut self,
        drive_num: usize,
        protected: bool,
    ) -> Result<()> {
        self.pc98_fdc.set_write_protected(drive_num, protected)
    }

    pub fn pc98_fdd_statuses(&self) -> [FddDriveStatus; 2] {
        self.pc98_fdc.drive_statuses()
    }

    pub fn has_dirty_pc98_fdc(&self) -> bool {
        self.pc98_fdc.has_dirty_disk()
    }

    pub fn flush_pc98_fdc_to_disk(&mut self) -> Result<()> {
        self.pc98_fdc.flush_to_disk()
    }

    pub fn pc98_sasi_int_tick(&mut self) {
        if let Some(id) = self.pc98_sasi_timer_id {
            self.timing.disable_timer(id);
        }
        if self.cbus.sasi_mut().fire_delayed_irq()
            && self
                .cbus
                .irq_router_mut()
                .assert(CbusSlotId::SASI, SASI_IRQ)
        {
            self.raise_irq(SASI_IRQ);
        }
        self.sync_pc98_sasi_dreq_and_irq();
    }

    pub fn pc98_sasi_mount_image(&mut self, unit: usize, image: HddImage) -> Result<()> {
        self.cbus.sasi_mut().mount_image(unit, image)?;
        if !self.mem_map.has_sasi_rom() {
            self.mem_map.set_pc98_default_sasi_rom();
        }
        Ok(())
    }

    pub fn pc98_hdd_statuses(&self) -> [SasiDriveStatus; 2] {
        self.cbus.sasi().drive_statuses()
    }

    pub fn has_dirty_pc98_sasi(&self) -> bool {
        self.cbus.sasi().has_dirty_disk()
    }

    pub fn flush_pc98_sasi_to_disk(&mut self) -> Result<()> {
        self.cbus.sasi_mut().flush_to_disk()
    }

    pub fn take_pc98_sasi_bios_trap(&mut self) -> bool {
        self.cbus.sasi_mut().take_bios_trap()
    }

    pub fn take_pc98_hdd_activity(&mut self) -> [DiskActivityKind; 2] {
        self.cbus.sasi_mut().take_activity()
    }

    pub fn attach_cbus_device(
        &mut self,
        dev: Box<dyn CbusDevice>,
    ) -> std::result::Result<CbusSlotId, String> {
        self.cbus
            .attach_custom(dev, &mut self.ports, &mut self.mem_map)
    }

    pub fn detach_cbus_device(&mut self, slot: CbusSlotId) -> Option<Box<dyn CbusDevice>> {
        let (dev, cleared_irqs) =
            self.cbus
                .detach_custom(slot, &mut self.ports, &mut self.mem_map)?;
        for irq in cleared_irqs {
            self.pic_pc98.clear_irq(irq);
        }
        Some(dev)
    }

    pub fn cbus_slot_infos(&self) -> Vec<CbusSlotInfo> {
        self.cbus.slot_infos(&self.mem_map)
    }

    pub fn on_cpu_freq_changed(&mut self, old_freq_hz: u64, new_freq_hz: u64) {
        let cycles = self.timing.cycles();
        // Flush elapsed virtual time and counters at the old frequency before switching.
        self.upd4990.advance_time(cycles, old_freq_hz);
        let trailing = self.pit8253.sync_pit2_to(cycles);
        self.pcspeaker.add_transitions(&trailing);
        self.accumulate_pit_elapsed_samples_at_freq(cycles, old_freq_hz);

        self.pit8253.set_cpu_freq(new_freq_hz);
        self.pc98_video
            .on_cpu_freq_changed(cycles, old_freq_hz, new_freq_hz);
        if self.cbus.sound86_enabled() {
            self.cbus.sound86_mut().on_cpu_freq_changed(new_freq_hz);
        }
        self.reschedule_pit_ch0();
        self.reschedule_pc98_vsync();
    }

    pub fn dipsw(&self) -> [u8; 3] {
        self.pc98_sys.dipsw.sw
    }

    pub fn set_dipsw(&mut self, dipsw: [u8; 3]) {
        self.initial_dipsw = dipsw;
        self.pc98_sys.dipsw.sw = dipsw;
    }

    pub fn memsw(&self) -> [u8; 8] {
        self.mem_map.read_memsw()
    }

    pub fn set_memsw(&mut self, memsw: [u8; 8]) {
        self.mem_map.set_initial_memsw(memsw);
        self.mem_map.write_memsw(memsw);
    }

    pub fn set_audio_volumes(&mut self, volume: AudioVolumeConfig) {
        let vol = volume.clamped();
        self.audio_volumes = vol;
        self.cbus.sound86_mut().set_gains(vol.opna, vol.pcm86);
        self.cbus.mpu98ii_mut().set_gain(vol.midi);
    }

    pub fn init(&mut self, config: &MachineConfig) {
        self.ports.clear();
        self.timing.clear_timers();
        self.initial_dipsw = config.pc98.dipsw;
        self.cbus
            .set_sound86_flags(config.pc98.enable_sound86, config.pc98.sound86_adpcm);

        let bios_data = config
            .pc98
            .bios_data
            .as_deref()
            .expect("PC-98 bios.rom data must be loaded");
        let itf_data = config
            .pc98
            .itf_data
            .as_deref()
            .expect("PC-98 itf.rom data must be loaded");

        self.mem_map.set_initial_memsw(config.pc98.memsw);
        self.mem_map.init(bios_data, itf_data);

        self.pc98_video.reset(&config.pc98.dipsw);
        if let Some(font_data) = config.pc98.font_data.as_deref() {
            self.pc98_video.load_font(font_data);
        }

        self.io_wait_enabled = config.pc98.io_wait_enabled;
        self.pending_bus_cycles = 0;
        self.pic_pc98.init();
        self.pit8253.set_base_freq_8mhz(config.pc98.pit_clock_8mhz);
        self.pit8253.init(&mut self.timing);
        self.i8237.init();
        self.sysport_pc98.reset();
        self.printer_pc98.reset();
        self.printer_pc98.set_8mhz(config.pc98.pit_clock_8mhz);
        self.upd4990.set_clock_source(config.pc98.rtc_clock);
        self.upd4990.reset();
        self.pc98_sys.reset(config.pc98.dipsw);
        let is_i286 = config.pc98.cpu == CpuModel::I286;
        let ext_kb = if is_i286 {
            normalize_ext_mem_kb(config.pc98.ext_mem_kb)
        } else {
            0
        };
        self.printer_pc98.set_v30(!is_i286);
        self.pc98_sys.cpu_ctrl.set_i286(is_i286);
        self.pc98_sys
            .necio
            .set_initial_mem_hole_15m(config.pc98.mem_hole_15m);
        self.mem_map
            .set_initial_mem_hole_15m(config.pc98.mem_hole_15m);
        self.mem_map.set_ext_ram_size((ext_kb as usize) * 1024);
        self.mem_map.set_a20_enabled(false);
        self.cpu_shutdown_reset_occurred = false;
        self.i8237
            .set_1mb_boundary(self.pc98_sys.necio.dma_1mb_boundary());
        self.pc98_kbd.reset();
        self.pc98_mouse.reset();
        self.reset_pcspeaker_state();
        self.cbus.irq_router_mut().reset();
        self.cbus.sasi_mut().reset();
        self.cbus.ide_mut().reset();

        if let Some(ref img) = config.pc98.fd0_data {
            self.pc98_fdc
                .insert_disk_with_protect(
                    0,
                    img.data.clone(),
                    img.path.clone(),
                    img.write_protected || config.pc98.fd0_write_protect,
                )
                .expect("Failed to mount PC-98 fd0 image");
        }
        if let Some(ref img) = config.pc98.fd1_data {
            self.pc98_fdc
                .insert_disk_with_protect(
                    1,
                    img.data.clone(),
                    img.path.clone(),
                    img.write_protected || config.pc98.fd1_write_protect,
                )
                .expect("Failed to mount PC-98 fd1 image");
        }
        let _ = self.cbus.sasi_mut().unmount(0);
        let _ = self.cbus.sasi_mut().unmount(1);
        if let Some(ref hd0) = config.pc98.hd0_path {
            let res = if config.pc98.hdd_cow_overlay {
                self.cbus.sasi_mut().mount_file_cow(0, hd0)
            } else {
                self.cbus.sasi_mut().mount_file(0, hd0)
            };
            res.expect("Failed to mount PC-98 hd0 (#0) image");
        }
        if let Some(ref hd1) = config.pc98.hd1_path {
            let res = if config.pc98.hdd_cow_overlay {
                self.cbus.sasi_mut().mount_file_cow(1, hd1)
            } else {
                self.cbus.sasi_mut().mount_file(1, hd1)
            };
            res.expect("Failed to mount PC-98 hd1 (#1) image");
        }
        if self.cbus.sasi().has_extended_or_ide_drive() {
            if config.pc98.sasi_rom_data.is_some() {
                log::warn!(
                    "Mounted HDD exceeds legacy SASI (<=40MB, 256B/sec); \
                     using built-in extended INT 1Bh BIOS stub instead of external sasi.rom"
                );
            }
            self.mem_map.set_pc98_default_sasi_rom();
        } else if let Some(sasi_rom) = config.pc98.sasi_rom_data.as_deref() {
            self.mem_map.set_pc98_sasi_rom(sasi_rom);
        } else if self.cbus.sasi().has_any_drive() {
            self.mem_map.set_pc98_default_sasi_rom();
        }

        self.register_pc98_base_timers();
        self.register_onboard_ports();

        if self.cbus.sound86_enabled() {
            if let Some(sound_rom) = config.pc98.sound_data.as_deref() {
                self.mem_map.set_pc98_sound_rom(sound_rom);
            } else {
                self.mem_map.set_pc98_default_sound_rom();
            }
            let freq = self.timing.freq();
            self.cbus.sound86_mut().reset(
                config.pc98.sound86_adpcm,
                config.pc98.sound86_irq,
                &config.pc98.rhythm_wavs,
                freq,
            );
            self.register_pc98_sound86_timers();
        } else {
            self.pc98_opna_timer_a_id = None;
            self.pc98_opna_timer_b_id = None;
            self.pc98_pcm86_timer_id = None;
        }

        self.cbus.set_mpu98ii_enabled(config.pc98.enable_mpu98ii);
        if self.cbus.mpu98ii_enabled() {
            let mpu = self.cbus.mpu98ii_mut();
            mpu.configure(config.pc98.mpu98ii_port, config.pc98.mpu98ii_irq);
            mpu.reset_keep_soundfont();
            if let Some(ref sf2_path) = config.pc98.midi_sf2_path {
                if let Err(err) = mpu.load_soundfont_path(sf2_path) {
                    log::error!(
                        "MPU-PC98II: Failed to load SoundFont '{}': {err}",
                        sf2_path.display()
                    );
                }
            } else {
                mpu.clear_soundfont();
            }
            self.register_pc98_mpu98ii_timer();
        } else {
            self.cbus.mpu98ii_mut().clear_soundfont();
            self.pc98_mpu98ii_timer_id = None;
        }

        self.cbus.register_custom_ext_roms(&mut self.mem_map);
        self.cbus.register_ports(&mut self.ports);
        self.set_audio_volumes(config.pc98.volume);
    }

    fn register_onboard_ports(&mut self) {
        self.ports.register_ports(
            DualPic8259::PC98_PORTS,
            Some(PortsCalleeId::Pc98PicRead),
            Some(PortsCalleeId::Pc98PicWrite),
        );
        self.ports.register_ports(
            Pit8253::PC98_PORTS,
            Some(PortsCalleeId::Pc98PitRead),
            Some(PortsCalleeId::Pc98PitWrite),
        );
        self.ports.register_ports(
            I8237A::PC98_DMAC_PORTS,
            Some(PortsCalleeId::Pc98DmacReadPort),
            Some(PortsCalleeId::Pc98DmacWritePort),
        );
        self.ports.register_ports(
            I8237A::PC98_PAGE_PORTS,
            Some(PortsCalleeId::Pc98DmacReadPage),
            Some(PortsCalleeId::Pc98DmacWritePage),
        );
        self.ports.register_port(
            I8237A::PC98_BOUND_PORT,
            None,
            Some(PortsCalleeId::Pc98DmacWriteBound),
        );
        self.ports.register_ports(
            Pc98SysPort8255::PC98_PORTS,
            Some(PortsCalleeId::Pc98SysPortRead),
            Some(PortsCalleeId::Pc98SysPortWrite),
        );
        self.ports.register_ports(
            Pc98Printer8255::PC98_PORTS,
            Some(PortsCalleeId::Pc98PrinterRead),
            Some(PortsCalleeId::Pc98PrinterWrite),
        );
        self.ports
            .register_port(Upd4990::PC98_PORT, None, Some(PortsCalleeId::Pc98RtcWrite));
        self.ports
            .register_ports(Pc98Nmi::PC98_PORTS, None, Some(PortsCalleeId::Pc98NmiWrite));
        self.ports.register_ports(
            Pc98CpuCtrl::PC98_PORTS,
            Some(PortsCalleeId::Pc98CpuCtrlRead),
            Some(PortsCalleeId::Pc98CpuCtrlWrite),
        );
        self.ports.register_ports(
            Pc98NecIo::PC98_PORTS,
            Some(PortsCalleeId::Pc98NecIoRead),
            Some(PortsCalleeId::Pc98NecIoWrite),
        );
        self.ports.register_ports(
            Pc98Artic::PC98_PORTS,
            Some(PortsCalleeId::Pc98ArticRead),
            Some(PortsCalleeId::Pc98ArticWrite),
        );
        self.ports.register_ports(
            Pc98Gdc::PC98_PORTS,
            Some(PortsCalleeId::Pc98GdcRead),
            Some(PortsCalleeId::Pc98GdcWrite),
        );
        self.ports.register_ports(
            Pc98Grcg::PC98_PORTS,
            Some(PortsCalleeId::Pc98GrcgRead),
            Some(PortsCalleeId::Pc98GrcgWrite),
        );
        self.ports
            .register_ports(Pc98Egc::PC98_PORTS, None, Some(PortsCalleeId::Pc98EgcWrite));
        self.ports.register_ports(
            Pc98Crtc::PC98_PORTS,
            None,
            Some(PortsCalleeId::Pc98CrtcWrite),
        );
        self.ports.register_ports(
            Pc98CgRom::PC98_PORTS,
            Some(PortsCalleeId::Pc98CgRomRead),
            Some(PortsCalleeId::Pc98CgRomWrite),
        );
        self.ports.register_ports(
            Pc98Keyboard::PC98_PORTS,
            Some(PortsCalleeId::Pc98KbdRead),
            Some(PortsCalleeId::Pc98KbdWrite),
        );
        self.ports.register_ports(
            Pc98Mouse::PC98_PORTS,
            Some(PortsCalleeId::Pc98MouseRead),
            Some(PortsCalleeId::Pc98MouseWrite),
        );
        self.ports.register_port(
            Pc98Mouse::PC98_CTRL_PORT,
            None,
            Some(PortsCalleeId::Pc98MouseWrite),
        );
        self.ports.register_port(
            Pc98Mouse::PC98_IRQRATE_PORT,
            None,
            Some(PortsCalleeId::Pc98MouseWrite),
        );
        self.ports.register_ports(
            Pc98P3Stubs::RS232C_STUB_PORTS,
            Some(PortsCalleeId::Pc98Rs232cStubRead),
            Some(PortsCalleeId::Pc98Rs232cStubWrite),
        );
        self.ports.register_ports(
            Pc98Fdc::PC98_PORTS,
            Some(PortsCalleeId::Pc98FdcRead),
            Some(PortsCalleeId::Pc98FdcWrite),
        );
    }

    /// System reset (ITF reboot) preserving mounted ROMs, font, rhythm WAVs, and FDD/HDD media.
    /// Flushes dirty disk writes before resetting hardware state.
    pub fn reset(&mut self, hard: bool) -> Result<()> {
        self.pc98_fdc.flush_to_disk()?;
        self.cbus.sasi_mut().flush_to_disk()?;

        let dipsw = if hard {
            self.initial_dipsw
        } else {
            self.pc98_sys.dipsw.sw
        };

        self.pending_bus_cycles = 0;
        self.timing.clear_timers();
        self.mem_map.reset(hard);
        self.pc98_video.reset(&dipsw);
        self.pc98_video.sync_frame_origin(0);
        self.pic_pc98.init();
        self.pit8253.init(&mut self.timing);
        self.i8237.init();
        self.sysport_pc98.reset();
        self.printer_pc98.reset();
        self.upd4990.reset();
        self.upd4990.reset_cpu_cycles(0);
        self.pc98_sys.reset(dipsw);
        self.pc98_kbd.reset();
        self.pc98_mouse.reset();
        self.pc98_fdc.reset();
        self.cbus.reset(self.timing.freq());
        self.reset_pcspeaker_state();
        self.register_pc98_base_timers();

        if self.cbus.sound86_enabled() {
            self.register_pc98_sound86_timers();
        } else {
            self.pc98_opna_timer_a_id = None;
            self.pc98_opna_timer_b_id = None;
            self.pc98_pcm86_timer_id = None;
        }
        if self.cbus.mpu98ii_enabled() {
            self.register_pc98_mpu98ii_timer();
        } else {
            self.pc98_mpu98ii_timer_id = None;
        }
        self.last_pit_cpu_cycles = 0;
        Ok(())
    }

    pub fn render_screen(&mut self) {
        self.pc98_video.render(self.mem_map.pc98_tvram());
    }

    pub fn texture_data(&self) -> (&[u32], usize, u32, u32) {
        self.pc98_video.texture_data()
    }

    pub fn timing_mut(&mut self) -> &mut Timing {
        &mut self.timing
    }

    pub fn timing_freq(&self) -> u64 {
        self.timing.freq()
    }

    pub fn next_fire_cycle(&self) -> u64 {
        self.timing.next_fire_cycle()
    }

    pub fn pcspeaker_tick(&mut self) {
        let cpu_cycles = self.timing.cycles();
        let cpu_freq = self.timing.freq();
        let trailing = self.pit8253.sync_pit2_to(cpu_cycles);
        self.pcspeaker.add_transitions(&trailing);
        self.accumulate_pit_elapsed_samples(cpu_cycles);
        self.pcspeaker.tick(cpu_cycles, cpu_freq);
    }

    pub fn pit8253_tick(&mut self) -> Pit8253Response {
        let cpu_cycles = self.timing.cycles();
        let res = self.pit8253.tick(cpu_cycles);
        self.pcspeaker.add_transitions(&res.transitions);
        self.accumulate_pit_elapsed_samples(cpu_cycles);
        self.reschedule_pit_ch0();
        res
    }

    pub fn pic8259_nextintr(&mut self) -> Option<u8> {
        self.pic_pc98.nextintr()
    }

    pub fn pic8259_nextintr_with_irq(&mut self) -> Option<(u8, u8)> {
        self.pic_pc98.nextintr_with_irq()
    }

    #[inline]
    pub fn has_ready_event(&self) -> bool {
        self.timing.has_ready_event()
    }

    pub fn pic8259_doirq(&mut self, irq: u8) {
        self.raise_irq(irq);
    }

    pub fn drain_audio_samples(&mut self) -> Vec<f32> {
        self.pcspeaker.flush_samples();
        let mut beep_samples = self.pcspeaker.drain_samples();
        let beep_gain = self.audio_volumes.beep;
        if (beep_gain - 1.0).abs() > f32::EPSILON {
            for s in &mut beep_samples {
                *s *= beep_gain;
            }
        }
        let cpu_cycles = self.timing.cycles();
        let cpu_freq = self.timing.freq();
        let mut out = if self.cbus.sound86_enabled() {
            let mixed =
                self.cbus
                    .sound86_mut()
                    .drain_mixed_samples(cpu_cycles, cpu_freq, beep_samples);
            if let Some(irq) = self.cbus.sound86_mut().take_pending_irq() {
                self.apply_pc98_sound86_action(
                    crate::machine::modules::audio::pc98_sound86::Sound86Action {
                        raise_irq: Some(irq),
                        ..Default::default()
                    },
                );
            }
            mixed
        } else {
            beep_samples
        };
        if self.cbus.mpu98ii_enabled() {
            self.cbus
                .mpu98ii_mut()
                .mix_into_samples(cpu_cycles, cpu_freq, &mut out);
        }
        let master = self.audio_volumes.master;
        if (master - 1.0).abs() > f32::EPSILON {
            for s in &mut out {
                *s = (*s * master).clamp(-1.0, 1.0);
            }
        }
        out
    }

    pub fn reset_cycles(&mut self, cpu_cycles: u64) {
        self.timing
            .set_frame_rate_hz(self.pc98_video.frame_rate_hz());
        self.timing.reset_cycles(cpu_cycles);
        self.pit8253.reset_cpu_cycles(cpu_cycles);
        self.pcspeaker.reset_cpu_cycles(cpu_cycles);
        self.upd4990.reset_cpu_cycles(cpu_cycles);
        if self.cbus.sound86_enabled() {
            self.cbus.sound86_mut().on_reset_cycles(cpu_cycles);
        }
        if self.cbus.mpu98ii_enabled() {
            self.cbus.mpu98ii_mut().on_reset_cycles(cpu_cycles);
        }
        self.last_pit_cpu_cycles = cpu_cycles;
    }

    pub fn update_timing(&mut self, cpu_cycles: u64) {
        self.timing.update(cpu_cycles);
    }

    pub fn remaining_cycles(&self) -> u64 {
        self.timing.remaining_cycles()
    }

    pub fn can_continue_exec(&self) -> bool {
        if self.timing.remaining_cycles() == 0 {
            return false;
        }
        !self.timing.has_ready_event()
    }

    pub fn take_callees(&mut self) -> Vec<TimerCalleeId> {
        self.timing.take_callees()
    }

    #[inline]
    fn read8_raw(&mut self, addr32: u32) -> u8 {
        match self.mem_map.read(addr32) {
            Ok((value, is_vram)) => {
                if is_vram {
                    let addr = addr32 & 0x0F_FFFF;
                    if (0xA4000..0xA5000).contains(&addr) {
                        return self.pc98_video.read_cg_window(addr32);
                    }
                    return self.pc98_video.read_gram_u8(addr32);
                }
                value
            }
            Err(_) => 0xFF,
        }
    }

    #[inline]
    fn write8_raw(&mut self, addr32: u32, value: u8) {
        if let Ok(true) = self.mem_map.write(addr32, value) {
            let addr = addr32 & 0x0F_FFFF;
            if (0xA4000..0xA5000).contains(&addr) {
                self.pc98_video.write_cg_window(addr32, value);
            } else {
                self.pc98_video.write_gram_u8(addr32, value);
            }
        }
    }

    /// Instruction-stream code/prefetch read (`is_fetch = true` when memory observation is active).
    #[inline]
    pub fn read8_fetch(&mut self, addr32: u32) -> u8 {
        let val = self.read8_raw(addr32);
        if (self.observe_mask & OBS_MEM) != 0 {
            let phys_addr24 = self.mem_map.resolve_addr24(addr32);
            self.observed_events
                .push(BusEvent::Memory(MemoryAccessEvent {
                    phys_addr24,
                    width: 1,
                    value: val as u16,
                    is_write: false,
                    is_fetch: true,
                }));
        }
        val
    }

    pub fn read8(&mut self, addr32: u32) -> u8 {
        let val = self.read8_raw(addr32);
        if (self.observe_mask & OBS_MEM) != 0 {
            let phys_addr24 = self.mem_map.resolve_addr24(addr32);
            self.observed_events
                .push(BusEvent::Memory(MemoryAccessEvent {
                    phys_addr24,
                    width: 1,
                    value: val as u16,
                    is_write: false,
                    is_fetch: false,
                }));
        }
        val
    }

    pub fn read16(&mut self, addr32: u32) -> u16 {
        let val = if self.mem_map.is_gram_mapped(addr32)
            && self.mem_map.is_gram_mapped(addr32.wrapping_add(1))
        {
            self.pc98_video.read_gram_u16(addr32)
        } else {
            let v1 = self.read8_raw(addr32) as u16;
            let v2 = (self.read8_raw(addr32.wrapping_add(1)) as u16) << 8;
            v1 | v2
        };
        if (self.observe_mask & OBS_MEM) != 0 {
            let phys_addr24 = self.mem_map.resolve_addr24(addr32);
            self.observed_events
                .push(BusEvent::Memory(MemoryAccessEvent {
                    phys_addr24,
                    width: 2,
                    value: val,
                    is_write: false,
                    is_fetch: false,
                }));
        }
        val
    }

    pub fn write8(&mut self, addr32: u32, value: u8) {
        self.write8_raw(addr32, value);
        if (self.observe_mask & OBS_MEM) != 0 {
            let phys_addr24 = self.mem_map.resolve_addr24(addr32);
            self.observed_events
                .push(BusEvent::Memory(MemoryAccessEvent {
                    phys_addr24,
                    width: 1,
                    value: value as u16,
                    is_write: true,
                    is_fetch: false,
                }));
        }
    }

    pub fn write16(&mut self, addr32: u32, value: u16) {
        if self.mem_map.is_gram_mapped(addr32)
            && self.mem_map.is_gram_mapped(addr32.wrapping_add(1))
        {
            self.pc98_video.write_gram_u16(addr32, value);
        } else {
            self.write8_raw(addr32, value as u8);
            self.write8_raw(addr32.wrapping_add(1), (value >> 8) as u8);
        }
        if (self.observe_mask & OBS_MEM) != 0 {
            let phys_addr24 = self.mem_map.resolve_addr24(addr32);
            self.observed_events
                .push(BusEvent::Memory(MemoryAccessEvent {
                    phys_addr24,
                    width: 2,
                    value,
                    is_write: true,
                    is_fetch: false,
                }));
        }
    }

    pub fn read_segment_u8(&mut self, x: u16, y: u16) -> u8 {
        self.read8(Self::segment_base(x) + y as u32)
    }

    pub fn read_segment_u16(&mut self, x: u16, y: u16) -> u16 {
        self.read16(Self::segment_base(x) + y as u32)
    }

    pub fn write_segment_u8(&mut self, x: u16, y: u16, z: u8) {
        self.write8(Self::segment_base(x) + y as u32, z);
    }

    pub fn write_segment_u16(&mut self, x: u16, y: u16, z: u16) {
        self.write16(Self::segment_base(x) + y as u32, z);
    }

    pub fn pc98_kbd_tick(&mut self) {
        let res = self.pc98_kbd.tick();
        if res.raise_irq1 {
            self.raise_irq(1);
        }
        if !res.keep_timer {
            if let Some(id) = self.pc98_kbd_timer_id {
                self.timing.disable_timer(id);
            }
        }
    }

    pub fn pc98_mouse_move_event(&mut self, x_rel: i32, y_rel: i32) {
        let cycles = self.timing.cycles();
        self.pc98_mouse.sync_event(x_rel, y_rel, cycles);
    }

    pub fn pc98_mouse_button_event(&mut self, left: bool, pressed: bool) {
        self.pc98_mouse.button_event(left, pressed);
    }

    pub fn pc98_mouse_tick(&mut self) {
        if self.pc98_mouse.tick() {
            self.raise_irq(Pc98Mouse::IRQ_NUMBER);
        }
    }

    pub fn pc98_opna_timer_a_tick(&mut self) {
        let cycles = self.timing.cycles();
        let freq = self.timing.freq();
        let action = self.cbus.sound86_mut().on_timer_a(cycles, freq);
        self.apply_pc98_sound86_action(action);
    }

    pub fn pc98_opna_timer_b_tick(&mut self) {
        let cycles = self.timing.cycles();
        let freq = self.timing.freq();
        let action = self.cbus.sound86_mut().on_timer_b(cycles, freq);
        self.apply_pc98_sound86_action(action);
    }

    pub fn pc98_pcm86_irq_tick(&mut self) {
        let cycles = self.timing.cycles();
        let freq = self.timing.freq();
        let action = self.cbus.sound86_mut().on_pcm86_irq_timer(cycles, freq);
        self.apply_pc98_sound86_action(action);
    }

    pub fn pc98_key_event(&mut self, scan_code: u8, pressed: bool) {
        let action = self.pc98_kbd.key_event(scan_code, pressed);
        self.apply_pc98_kbd_action(action);
    }

    pub fn take_pc98_fdd_activity(&mut self) -> [DiskActivityKind; 2] {
        self.pc98_fdc.take_activity()
    }

    pub fn pc98_mpu98ii_tick(&mut self) {
        let cycles = self.timing.cycles();
        let freq = self.timing.freq();
        let action = self.cbus.mpu98ii_mut().on_timer_tick(cycles, freq);
        self.apply_pc98_mpu98ii_action(action);
    }

    pub fn set_midi_soundfont(
        &mut self,
        loaded: Option<LoadedSoundFont>,
    ) -> std::result::Result<(), String> {
        self.cbus.mpu98ii_mut().set_loaded_soundfont(loaded)
    }

    pub fn midi_sf2_error(&self) -> Option<String> {
        self.cbus.mpu98ii().last_sf2_error().map(str::to_string)
    }

    pub fn mpu98ii_status(&self) -> Mpu98iiStatus {
        self.cbus.mpu98ii().status(self.cbus.mpu98ii_enabled())
    }

    /// Enables or disables PC-9801 hardware I/O wait states and DMA bus-hold cycle accounting.
    pub fn set_io_wait_enabled(&mut self, enabled: bool) {
        self.io_wait_enabled = enabled;
    }

    #[inline]
    pub fn io_wait_enabled(&self) -> bool {
        self.io_wait_enabled
    }

    /// Consumes bus wait cycles (I/O waits + DMA bus-hold) accumulated during the last instruction.
    #[inline]
    pub fn take_pending_bus_cycles(&mut self) -> u64 {
        std::mem::take(&mut self.pending_bus_cycles)
    }

    /// Switches PIT base clock (`1.9968MHz` vs `2.4576MHz`) and port `0x42` bit5 together.
    pub fn set_system_clock_8mhz(&mut self, is_8mhz: bool) {
        self.pit8253.set_base_freq_8mhz(is_8mhz);
        self.printer_pc98.set_8mhz(is_8mhz);
        self.reschedule_pit_ch0();
    }

    pub fn set_rtc_clock_source(&mut self, source: RtcClockSource) {
        self.upd4990.set_clock_source(source);
        self.upd4990.reset_cpu_cycles(self.timing.cycles());
    }

    #[inline]
    pub fn target_frame_rate_hz(&self) -> f64 {
        self.timing.frame_rate_hz()
    }

    #[inline]
    pub(crate) fn observe_mask(&self) -> u8 {
        self.observe_mask
    }

    #[inline]
    pub(crate) fn set_observe_mask(&mut self, mask: u8) {
        self.observe_mask = mask;
        if mask == 0 {
            self.observed_events.clear();
        }
    }

    #[inline]
    pub(crate) fn has_observed_events(&self) -> bool {
        !self.observed_events.is_empty()
    }

    #[inline]
    pub(crate) fn take_observed_events(&mut self) -> Vec<BusEvent> {
        std::mem::take(&mut self.observed_events)
    }

    #[inline]
    pub(crate) fn restore_observed_events_buf(&mut self, mut buf: Vec<BusEvent>) {
        buf.clear();
        if self.observed_events.capacity() < buf.capacity() {
            self.observed_events = buf;
        }
    }

    /// Asserts `irq` on the PIC and emits `BusEvent::IrqRaised` when `OBS_INT` is active.
    #[inline]
    pub fn raise_irq(&mut self, irq: u8) {
        self.pic_pc98.doirq(irq);
        if (self.observe_mask & OBS_INT) != 0 {
            self.observed_events
                .push(BusEvent::IrqRaised(IrqEvent { irq }));
        }
    }

    /// Records a software `INT` event (`INT imm8`, `INT 3`, `INTO`) when `OBS_INT` is active.
    #[inline]
    pub(crate) fn record_software_int(&mut self, int_num: u8, ax: u16, cs: u16, ip: u16) {
        if (self.observe_mask & OBS_INT) != 0 {
            self.observed_events
                .push(BusEvent::SoftwareInt(SoftwareIntEvent {
                    int_num,
                    ax,
                    cs,
                    ip,
                }));
        }
    }

    fn reschedule_pit_ch0(&mut self) {
        let Some(id) = self.pc98_pit_timer_id else {
            return;
        };
        let now = self.timing.cycles();
        if let Some(target) = self.pit8253.next_irq0_cycle(now) {
            self.timing.schedule_at(id, target);
        } else {
            self.timing.disable_timer(id);
        }
    }

    fn reschedule_pc98_vsync(&mut self) {
        let Some(id) = self.pc98_vsync_timer_id else {
            return;
        };
        let now = self.timing.cycles();
        let freq = self.timing.freq();
        let target = self.pc98_video.next_vsync_cycle(now, freq);
        self.timing
            .set_frame_rate_hz(self.pc98_video.frame_rate_hz());
        self.timing.schedule_at(id, target);
    }

    fn reset_pcspeaker_state(&mut self) {
        self.pcspeaker = PcSpeaker::new();
        self.pcspeaker
            .set_volume(Self::pc98_beep_volume(self.pc98_sys.dipsw.beep_vol));
        self.pcspeaker.select_gate(PC_SPEAKER_USE_TIMER2);
        self.pcspeaker.set_gate_state(PC_SPEAKER_GATE_TIMER2, 1);
        self.pcspeaker.reset_muted();
        self.pcspeaker.set_output_filter_enabled(true);
    }

    fn register_pc98_base_timers(&mut self) {
        let pit_id = self.timing.add_oneshot_timer(TimerCalleeId::I8253);
        self.pc98_pit_timer_id = Some(pit_id);
        self.reschedule_pit_ch0();

        let vsync_id = self.timing.add_oneshot_timer(TimerCalleeId::Pc98Vsync);
        self.pc98_vsync_timer_id = Some(vsync_id);
        self.pc98_video.sync_frame_origin(self.timing.cycles());
        self.reschedule_pc98_vsync();

        self.pc98_fdc_timer_id = Some(self.timing.add_oneshot_timer(TimerCalleeId::Pc98FdcInt));
        self.pc98_sasi_timer_id = Some(self.timing.add_oneshot_timer(TimerCalleeId::Pc98SasiInt));
        self.pc98_kbd_timer_id = Some(self.timing.add_periodic_freq_timer(
            TimerCalleeId::Pc98Kbd,
            PC98_KBD_XFER_HZ,
            false,
        ));
        self.pc98_mouse_timer_id = Some(self.timing.add_periodic_freq_timer(
            TimerCalleeId::Pc98Mouse,
            120.0,
            true,
        ));
    }

    fn register_pc98_sound86_timers(&mut self) {
        self.pc98_opna_timer_a_id = Some(self.timing.add_periodic_cycle_timer(
            TimerCalleeId::Pc98OpnaTimerA,
            1000,
            false,
        ));
        self.pc98_opna_timer_b_id = Some(self.timing.add_periodic_cycle_timer(
            TimerCalleeId::Pc98OpnaTimerB,
            1000,
            false,
        ));
        self.pc98_pcm86_timer_id = Some(self.timing.add_periodic_cycle_timer(
            TimerCalleeId::Pc98Pcm86Irq,
            1000,
            false,
        ));
    }

    fn register_pc98_mpu98ii_timer(&mut self) {
        self.pc98_mpu98ii_timer_id = Some(self.timing.add_periodic_cycle_timer(
            TimerCalleeId::Pc98Mpu98ii,
            1000,
            false,
        ));
    }

    fn segment_base(x: u16) -> u32 {
        (x as u32) << 4
    }

    fn accumulate_pit_elapsed_samples(&mut self, cpu_cycles: u64) {
        let cpu_freq = self.timing.freq();
        self.accumulate_pit_elapsed_samples_at_freq(cpu_cycles, cpu_freq);
    }

    fn accumulate_pit_elapsed_samples_at_freq(&mut self, cpu_cycles: u64, cpu_freq: u64) {
        let pit_elapsed_cpu = cpu_cycles.saturating_sub(self.last_pit_cpu_cycles);
        self.last_pit_cpu_cycles = cpu_cycles;
        let pit_elapsed_samples = if cpu_freq == 0 {
            0.0
        } else {
            pit_elapsed_cpu as f64 / cpu_freq as f64 * SAMPLE_RATE
        };
        self.pcspeaker
            .accumulate_pit_tick_samples(pit_elapsed_samples);
    }
}
