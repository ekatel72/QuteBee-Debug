// SPDX-License-Identifier: GPL-2.0-or-later

use super::{make_p20_test_config, make_pc98_machine};
use crate::{
    machine::{
        AudioVolumeConfig, CbusAction, CbusDevice, CbusDeviceKind, CbusIoCtx, CbusSlotId, Machine,
        MachineConfig, Pc98Config,
    },
    types::{PC98_BIOS_ROM_SIZE, PC98_DEFAULT_SPEED, PC98_ITF_ROM_SIZE},
};
use std::collections::VecDeque;
use std::path::Path;

struct DummyCbusBoard {
    reg16: u16,
    rom: Vec<u8>,
}

impl CbusDevice for DummyCbusBoard {
    fn name(&self) -> &str {
        "Test C-Bus Board"
    }
    fn io_ports(&self) -> &[u16] {
        &[0xD000, 0xD002]
    }
    fn irq(&self) -> Option<u8> {
        Some(6)
    }
    fn ext_rom(&self) -> Option<(u32, &[u8])> {
        Some((0xD8000, &self.rom))
    }
    fn reset(&mut self) {
        self.reg16 = 0;
    }
    fn read_io8(&mut self, port: u16, _ctx: CbusIoCtx) -> (u8, CbusAction) {
        match port {
            0xD000 => (self.reg16 as u8, CbusAction::default()),
            0xD002 => (
                (self.reg16 >> 8) as u8,
                CbusAction {
                    deassert_irq: Some(6),
                    ..Default::default()
                },
            ),
            _ => (0xFF, CbusAction::default()),
        }
    }
    fn write_io8(&mut self, port: u16, value: u8, _ctx: CbusIoCtx) -> CbusAction {
        match port {
            0xD000 => {
                self.reg16 = (self.reg16 & 0xFF00) | value as u16;
                CbusAction::default()
            }
            0xD002 => {
                self.reg16 = (self.reg16 & 0x00FF) | ((value as u16) << 8);
                CbusAction {
                    assert_irq: Some(6),
                    ..Default::default()
                }
            }
            _ => CbusAction::default(),
        }
    }
    fn read_io16(&mut self, port: u16, _ctx: CbusIoCtx) -> Option<(u16, CbusAction)> {
        if port == 0xD000 {
            Some((self.reg16, CbusAction::default()))
        } else {
            None
        }
    }
    fn write_io16(&mut self, port: u16, value: u16, _ctx: CbusIoCtx) -> Option<CbusAction> {
        if port == 0xD000 {
            self.reg16 = value;
            Some(CbusAction::default())
        } else {
            None
        }
    }
}

struct OverlapBoard(Vec<u8>);

impl CbusDevice for OverlapBoard {
    fn name(&self) -> &str {
        "Overlap Board"
    }
    fn io_ports(&self) -> &[u16] {
        &[0xD100]
    }
    fn ext_rom(&self) -> Option<(u32, &[u8])> {
        Some((0xCC000, &self.0)) // Collides with PC-9801-86 Sound ROM
    }
    fn reset(&mut self) {}
    fn read_io8(&mut self, _port: u16, _ctx: CbusIoCtx) -> (u8, CbusAction) {
        (0xFF, CbusAction::default())
    }
    fn write_io8(&mut self, _port: u16, _value: u8, _ctx: CbusIoCtx) -> CbusAction {
        CbusAction::default()
    }
}

#[test]
fn pc98_p6_beep_produces_audible_waveform_during_bios_boot() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let rom_dir = root.join("roms98/mixed");
    let bios_path = rom_dir.join("bios_ux.rom");
    let itf_path = rom_dir.join("itf_ux.rom");
    if !bios_path.exists() || !itf_path.exists() {
        return;
    }

    let mut m = make_pc98_machine(
        std::fs::read(&bios_path).expect("read bios_ux.rom"),
        std::fs::read(&itf_path).expect("read itf_ux.rom"),
    );

    let mut events = VecDeque::new();
    let mut peak_beep = 0.0f32;
    let mut audible_frames = 0usize;
    let mut silent_frames_after_beep = 0usize;

    for _frame in 0..240 {
        m.execute_frame(&mut events);
        let samples = m.drain_audio_samples();
        assert!(
            !samples.is_empty(),
            "PC-98 audio stream should produce samples"
        );
        let frame_peak = samples.iter().fold(0.0f32, |acc, &v| acc.max(v.abs()));
        if frame_peak > 0.05 {
            audible_frames += 1;
            peak_beep = peak_beep.max(frame_peak);
        } else if audible_frames > 0 && frame_peak < 0.01 {
            silent_frames_after_beep += 1;
        }
    }

    assert!(
        peak_beep > 0.05 && audible_frames >= 2,
        "Expected audible BIOS startup Pi-Po beep, got peak={peak_beep}, audible_frames={audible_frames}"
    );
    assert!(
        silent_frames_after_beep >= 5,
        "Expected beep to mute back to silence after BIOS startup, got silent_after={silent_frames_after_beep}"
    );
}

#[test]
fn pc98_p9_sound86_id_rom_opna_fm_ssg_and_timer_irq12() {
    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let mut sound_rom = vec![0x00; crate::types::PC98_SOUND_ROM_SIZE];
    sound_rom[0x2E00..0x2E09]
        .copy_from_slice(&[0x01, 0x00, 0x00, 0x00, 0xD2, 0x00, 0x08, 0x00, 0xCB]);

    let config = MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            bios_data: Some(bios),
            itf_data: Some(itf),
            sound_data: Some(sound_rom),
            ..Pc98Config::default()
        },
    };
    let mut m = Machine::new();
    m.init(config);

    // 1. Sound BIOS ROM at 0xCC000..=0xCFFFF is readable and write-protected
    assert_eq!(m.data_bus.read8(0xCEE00), 0x01);
    assert_eq!(m.data_bus.read8(0xCEE04), 0xD2);
    m.data_bus.write8(0xCEE00, 0x99);
    assert_eq!(m.data_bus.read8(0xCEE00), 0x01);

    // 2. Board ID (0xA460), OPNA ID (reg 0xFF = 0x01), and IRQ12 ID (SSG reg 0x0E = 0xFF)
    assert_eq!(m.data_bus.read_port_u8(0xA460), 0x40);
    assert_eq!(m.data_bus.read_port_u8(0x018C), 0xFF); // extended disabled until 0xA460 bit0=1
    m.data_bus.write_port_u8(0xA460, 0x01);
    assert_eq!(m.data_bus.read_port_u8(0xA460), 0x41);
    assert_ne!(m.data_bus.read_port_u8(0x018C), 0xFF);

    m.data_bus.write_port_u8(0x0188, 0xFF);
    assert_eq!(m.data_bus.read_port_u8(0x018A), 0x01);
    m.data_bus.write_port_u8(0x0188, 0x0E);
    assert_eq!(m.data_bus.read_port_u8(0x018A), 0xFF);

    // 3. Play FM Ch0 (Left only) and verify stereo panning output
    let write_opna_lo = |bus: &mut crate::machine::data_bus::DataBus, reg: u8, val: u8| {
        bus.write_port_u8(0x0188, reg);
        bus.write_port_u8(0x018A, val);
    };
    write_opna_lo(&mut m.data_bus, 0x3C, 0x01); // Ch0 OP4 MUL=1
    write_opna_lo(&mut m.data_bus, 0x4C, 0x00); // TL=0
    write_opna_lo(&mut m.data_bus, 0x5C, 0x1F); // AR=31
    write_opna_lo(&mut m.data_bus, 0x6C, 0x00); // D1R=0
    write_opna_lo(&mut m.data_bus, 0x7C, 0x00); // D2R=0
    write_opna_lo(&mut m.data_bus, 0x8C, 0x0F); // SL=0, RR=15
    write_opna_lo(&mut m.data_bus, 0xB0, 0x07); // Alg 7
    write_opna_lo(&mut m.data_bus, 0xB4, 0x80); // L only
    write_opna_lo(&mut m.data_bus, 0xA4, 0x22);
    write_opna_lo(&mut m.data_bus, 0xA0, 0x9A);
    write_opna_lo(&mut m.data_bus, 0x28, 0x80); // Key-ON Ch0 OP4

    // 4. Enable OPNA Timer A (fast period) and unmask ONLY IRQ12 (Master IR7 + Slave IR4)
    m.data_bus.write_port_u8(0x02, 0x7F);
    m.data_bus.write_port_u8(0x0A, 0xEF);
    write_opna_lo(&mut m.data_bus, 0x24, 0xFC); // Timer A ~0.29 ms
    write_opna_lo(&mut m.data_bus, 0x25, 0x00);
    write_opna_lo(&mut m.data_bus, 0x27, 0x05); // Load + Enable Timer A

    let mut events = VecDeque::new();
    m.execute_frame(&mut events);
    let samples = m.drain_audio_samples();
    assert!(!samples.is_empty());

    let mut peak_l = 0.0f32;
    let mut peak_r = 0.0f32;
    for chunk in samples.as_chunks::<2>().0 {
        peak_l = peak_l.max(chunk[0].abs());
        peak_r = peak_r.max(chunk[1].abs());
    }
    assert!(
        peak_l > 0.05,
        "Expected audible FM left channel, got {peak_l}"
    );
    assert!(
        peak_r < 0.001,
        "Expected silent FM right channel when panned L, got {peak_r}"
    );

    // Timer A should have overflowed and raised IRQ12 -> INT 14h
    assert_eq!(m.data_bus.read_port_u8(0x0188) & 0x01, 0x01);
    assert_eq!(m.data_bus.pic8259_nextintr(), Some(0x14));
}

#[test]
fn pc98_p9_pcm86_fifo_stereo_playback_and_irq12() {
    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let mut m = make_pc98_machine(bios, itf);

    // Unmask only IRQ12 (Master IR7 + Slave IR4)
    m.data_bus.write_port_u8(0x02, 0x7F);
    m.data_bus.write_port_u8(0x0A, 0xEF);

    // Configure 86PCM: 0dB vol, 22.05kHz (rate idx 2), 16-bit stereo, IRQ threshold 128 bytes
    m.data_bus.write_port_u8(0xA466, 0xA0);
    m.data_bus.write_port_u8(0xA468, 0x0A); // FIFO reset + rate 2
    m.data_bus.write_port_u8(0xA468, 0x02); // release reset
    m.data_bus.write_port_u8(0xA46A, 0x30); // 16-bit stereo
    m.data_bus.write_port_u8(0xA468, 0x22); // bit5=1 -> next 0xA46A sets FIFO threshold
    m.data_bus.write_port_u8(0xA46A, 0x00); // threshold = 128 bytes

    assert_eq!(m.data_bus.read_port_u8(0xA466) & 0x40, 0x40); // empty before writes

    // Push 256 stereo 16-bit BE frames (1024 bytes): L = +20000 (0x4E20), R = -20000 (0xB1E0)
    for _ in 0..256 {
        m.data_bus.write_port_u8(0xA46C, 0x4E);
        m.data_bus.write_port_u8(0xA46C, 0x20);
        m.data_bus.write_port_u8(0xA46C, 0xB1);
        m.data_bus.write_port_u8(0xA46C, 0xE0);
    }
    assert_eq!(m.data_bus.read_port_u8(0xA466) & 0xC0, 0x00);

    // Start playback with FIFO IRQ enabled (0x80 | 0x20 | 0x02 = 0xA2)
    m.data_bus.write_port_u8(0xA468, 0xA2);

    let mut events = VecDeque::new();
    m.execute_frame(&mut events);
    let samples = m.drain_audio_samples();

    let mut max_l = 0.0f32;
    let mut min_r = 0.0f32;
    for chunk in samples.as_chunks::<2>().0 {
        max_l = max_l.max(chunk[0]);
        min_r = min_r.min(chunk[1]);
    }
    assert!(
        max_l > 0.25,
        "Expected positive L 86PCM output, got {max_l}"
    );
    assert!(
        min_r < -0.25,
        "Expected negative R 86PCM output, got {min_r}"
    );

    // Within 1 frame (16.7ms @ 22.05kHz = 368 frames consumed > 256), FIFO dropped below threshold -> IRQ12
    assert_eq!(m.data_bus.read_port_u8(0xA468) & 0x10, 0x10);
    assert_eq!(m.data_bus.pic8259_nextintr(), Some(0x14));

    // Clear FIFO IRQ via falling edge of bit 4
    m.data_bus.write_port_u8(0xA468, 0xB2);
    m.data_bus.write_port_u8(0xA468, 0xA2);
    assert_eq!(m.data_bus.read_port_u8(0xA468) & 0x10, 0x00);
}

#[test]
fn pc98_p9_real_sound_ux_rom_and_rhythm_wavs_load_and_play() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../roms98/mixed");
    let bios_path = base.join("bios_ux.rom");
    let itf_path = base.join("itf_ux.rom");
    let sound_path = base.join("sound_ux.rom");
    let bd_path = base.join("2608_bd.wav");
    if !bios_path.exists() || !itf_path.exists() || !sound_path.exists() || !bd_path.exists() {
        return;
    }

    let config = MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            bios_data: Some(std::fs::read(&bios_path).expect("read bios_ux.rom")),
            itf_data: Some(std::fs::read(&itf_path).expect("read itf_ux.rom")),
            sound_data: Some(std::fs::read(&sound_path).expect("read sound_ux.rom")),
            rhythm_wavs: [
                Some(std::fs::read(&bd_path).expect("read 2608_bd.wav")),
                None,
                None,
                None,
                None,
                None,
            ],
            ..Pc98Config::default()
        },
    };
    let mut m = Machine::new();
    m.init(config);

    // Verify real sound_ux.rom NEC Sound BIOS signature at 0xCC000 + 0x2E00
    assert_eq!(m.data_bus.read8(0xCEE00), 0x01);
    assert_eq!(m.data_bus.read8(0xCEE04), 0xD2);

    // Enable OPNA extended mode and trigger BD rhythm sample
    m.data_bus.write_port_u8(0xA460, 0x01);
    m.data_bus.write_port_u8(0x0188, 0x11);
    m.data_bus.write_port_u8(0x018A, 0x3F); // total level max
    m.data_bus.write_port_u8(0x0188, 0x18);
    m.data_bus.write_port_u8(0x018A, 0xDF); // BD L+R max
    m.data_bus.write_port_u8(0x0188, 0x10);
    m.data_bus.write_port_u8(0x018A, 0x01); // Key-ON BD

    let mut events = VecDeque::new();
    m.execute_frame(&mut events);
    let samples = m.drain_audio_samples();
    let peak = samples.iter().fold(0.0f32, |acc, &v| acc.max(v.abs()));
    assert!(
        peak > 0.05,
        "Expected audible real 2608_bd.wav rhythm output, got peak={peak}"
    );
}

#[test]
fn pc98_beep_pwm_pcm_demodulates_cleanly_without_dc_drift() {
    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let mut m = make_pc98_machine(bios, itf);

    // Configure PIT ch1 (BEEP) in Mode 0, LSB-only (0x50) and unmute BEEP (0x37 <- 0x06)
    m.data_bus.write_port_u8(0x77, 0x50);
    m.data_bus.write_port_u8(0x37, 0x06);

    // Feed 3 frames (50 ms) of 10 kHz PWM modulated by a 500 Hz sine wave,
    // interleaved with ch0 writes (0x71) to verify zero timestamp desync.
    let mut cpu_cycles = 0u64;
    let mut frame_samples: Vec<Vec<f32>> = Vec::new();
    for _frame in 0..3u64 {
        m.data_bus.reset_cycles(cpu_cycles);
        let frame_start = cpu_cycles;
        for pulse in 0..167u64 {
            let t_cyc = frame_start + pulse * 1000;
            let t_sec = t_cyc as f64 / 10_000_000.0;
            let duty = 0.5 + 0.35 * (2.0 * std::f64::consts::PI * 500.0 * t_sec).sin();
            let width = (duty * 245.0).round().clamp(5.0, 240.0) as u8;

            m.data_bus.update_timing(t_cyc);
            m.data_bus.write_port_u8(0x73, width);

            // Mid-pulse PIT tick + ch0 write to stress ch0/ch1 synchronization
            let mid_cyc = t_cyc + 500;
            m.data_bus.update_timing(mid_cyc);
            let _ = m.data_bus.pit8253_tick();
            if pulse % 4 == 0 {
                m.data_bus.write_port_u8(0x71, 0xFF);
            }
        }
        cpu_cycles = frame_start + 166_667;
        m.data_bus.update_timing(cpu_cycles);
        m.data_bus.pcspeaker_tick();
        frame_samples.push(m.data_bus.drain_audio_samples());
    }

    // Measure frames 1..3 (1600 stereo frames after startup transient)
    let mut mono: Vec<f32> = Vec::new();
    for f in &frame_samples[1..] {
        for ch in f.as_chunks::<2>().0 {
            mono.push(ch[0]);
        }
    }
    let peak = mono.iter().fold(0.0f32, |a, &v| a.max(v.abs()));
    assert!(
        peak > 0.03 && peak < 0.35,
        "Expected bounded demodulated BEEP PWM amplitude (0.03..0.35), got peak={peak}"
    );

    let dft_mag = |freq_hz: f64| -> f64 {
        let n = mono.len() as f64;
        let w = 2.0 * std::f64::consts::PI * freq_hz / crate::types::SAMPLE_RATE;
        let mut re = 0.0f64;
        let mut im = 0.0f64;
        for (i, &x) in mono.iter().enumerate() {
            let a = w * i as f64;
            re += x as f64 * a.cos();
            im -= x as f64 * a.sin();
        }
        2.0 * (re * re + im * im).sqrt() / n
    };

    let voice_500 = dft_mag(500.0);
    let carrier_10k = dft_mag(10_000.0);
    assert!(
        voice_500 > 0.03,
        "Expected strong 500Hz demodulated voice tone, got {voice_500}"
    );
    assert!(
        carrier_10k < voice_500 * 0.25,
        "Expected 10kHz PWM carrier suppressed relative to 500Hz voice: voice={voice_500:.4}, carrier={carrier_10k:.4}"
    );
}

#[test]
fn pc98_p13_audio_volume_balance() {
    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let mut m = make_pc98_machine(bios, itf);

    // Enable BEEP (unmute via SysPort Port C bit3=0) and advance 1 frame
    m.data_bus.write_port_u8(0x37, 0x06);
    m.set_audio_volumes(AudioVolumeConfig {
        master: 0.0,
        opna: 1.0,
        pcm86: 1.0,
        beep: 1.0,
        midi: 1.0,
    });
    let mut events = VecDeque::new();
    m.execute_frame(&mut events);
    let muted = m.drain_audio_samples();
    assert!(
        muted.iter().all(|&s| s == 0.0),
        "master=0.0 must produce silence"
    );
}

#[test]
fn p20_cbus_sound86_enable_toggle_controls_ports_and_ext_rom() {
    // Sound86 disabled -> Sound ROM 0xCC000 and OPNA/86PCM ports are unmapped (0xFF)
    let mut m = Machine::new();
    m.init(make_p20_test_config(false));

    assert_eq!(m.data_bus.read8(0xCC000 + 0x2E00), 0xFF);
    assert_eq!(m.data_bus.read_port_u8(0xA460), 0xFF);
    let infos = m.data_bus.cbus_slot_infos();
    let s86 = infos
        .iter()
        .find(|i| i.slot == crate::machine::CbusSlotId::SOUND86)
        .unwrap();
    assert!(!s86.enabled);
    assert!(s86.ext_rom.is_none());

    // Sound86 enabled -> Sound ROM 0xCC000 (16KB) and 0xA460 board ID respond
    let mut m_on = Machine::new();
    m_on.init(make_p20_test_config(true));

    assert_eq!(m_on.data_bus.read8(0xCC000 + 0x2E00), 0x01);
    assert_eq!(m_on.data_bus.read_port_u8(0xA460) & 0xF0, 0x40);
    let infos_on = m_on.data_bus.cbus_slot_infos();
    let s86_on = infos_on
        .iter()
        .find(|i| i.slot == crate::machine::CbusSlotId::SOUND86)
        .unwrap();
    assert!(s86_on.enabled);
    assert_eq!(s86_on.ext_rom, Some((0xCC000, 0x4000)));
}

#[test]
fn p20_cbus_custom_device_attach_io16_ext_rom_irq_and_detach() {
    let mut rom = vec![0x90u8; 0x1000];
    rom[0] = 0x55;
    rom[1] = 0xAA;

    let mut m = Machine::new();
    m.init(make_p20_test_config(true));

    let slot = m
        .data_bus
        .attach_cbus_device(Box::new(DummyCbusBoard { reg16: 0, rom }))
        .expect("custom C-Bus board should attach cleanly");

    // Extension ROM is readable and write-protected
    assert_eq!(m.data_bus.read8(0xD8000), 0x55);
    assert_eq!(m.data_bus.read8(0xD8001), 0xAA);
    m.data_bus.write8(0xD8000, 0x00);
    assert_eq!(m.data_bus.read8(0xD8000), 0x55);

    // Native 16-bit I/O works through C-Bus dispatch
    m.data_bus.write_port_u16(0xD000, 0xBEEF);
    assert_eq!(m.data_bus.read_port_u16(0xD000), 0xBEEF);

    // Writing 0xD002 raises IRQ 6 on master PIC (unmask IRQ 6 first)
    m.data_bus.write_port_u8(0x02, 0x00);
    m.data_bus.write_port_u8(0xD002, 0x12);
    assert_eq!(m.data_bus.pic8259_nextintr(), Some(0x0E)); // INT 0Eh = IRQ 6

    // Detaching restores open bus for both I/O ports and extension ROM
    assert!(m.data_bus.detach_cbus_device(slot).is_some());
    assert_eq!(m.data_bus.read_port_u8(0xD000), 0xFF);
    assert_eq!(m.data_bus.read8(0xD8000), 0xFF);
}

#[test]
fn p20_cbus_ext_rom_overlap_is_rejected() {
    let mut m = Machine::new();
    m.init(make_p20_test_config(true));

    let err = m
        .data_bus
        .attach_cbus_device(Box::new(OverlapBoard(vec![0xAA; 0x1000])))
        .expect_err("overlapping extension ROM must be rejected");
    assert!(err.contains("overlaps"), "unexpected error: {err}");
    // Port 0xD100 must NOT remain registered after failed attach
    assert_eq!(m.data_bus.read_port_u8(0xD100), 0xFF);
}

#[test]
fn p19_mpu98ii_cbus_slot_io_irq_and_disabled_open_bus() {
    // 1. Disabled by default: 0xE0D0 / 0xE0D2 return 0xFF (open bus)
    let mut cfg_off = make_p20_test_config(true);
    cfg_off.pc98.enable_mpu98ii = false;
    let mut m_off = Machine::new();
    m_off.init(cfg_off);
    assert_eq!(m_off.data_bus.read_port_u8(0xE0D0), 0xFF);
    assert_eq!(m_off.data_bus.read_port_u8(0xE0D2), 0xFF);

    // 2. Enabled on default port 0xE0D0 / IRQ 6 (INT 0Eh)
    let mut cfg_on = make_p20_test_config(true);
    cfg_on.pc98.enable_mpu98ii = true;
    cfg_on.pc98.mpu98ii_port = 0xE0D0;
    cfg_on.pc98.mpu98ii_irq = 6;
    let mut m = Machine::new();
    m.init(cfg_on);

    // Verify Slot 3 metadata via CbusManager
    let infos = m.data_bus.cbus_slot_infos();
    let mpu_info = infos
        .iter()
        .find(|i| i.slot == CbusSlotId::MPU98II)
        .expect("MPU98II slot info must exist");
    assert_eq!(mpu_info.kind, CbusDeviceKind::Mpu98ii);
    assert!(mpu_info.enabled);
    assert_eq!(mpu_info.irq, Some(6));
    assert_eq!(mpu_info.io_ports, vec![0xE0D0, 0xE0D2]);

    // Unmask IRQ 6 on Master PIC (port 0x02)
    m.data_bus.write_port_u8(0x02, 0x00);

    // Status initially 0x80 (RX empty, TX ready)
    assert_eq!(m.data_bus.read_port_u8(0xE0D2), 0x80);

    // Enter UART mode (0x3F) -> status 0x00, IRQ 6 (INT 0Eh), Data 0xFE
    m.data_bus.write_port_u8(0xE0D2, 0x3F);
    assert_eq!(m.data_bus.read_port_u8(0xE0D2), 0x00);
    assert_eq!(m.data_bus.pic8259_nextintr(), Some(0x0E));
    assert_eq!(m.data_bus.read_port_u8(0xE0D0), 0xFE);
    assert_eq!(m.data_bus.read_port_u8(0xE0D2), 0x80);

    // Custom port 0xD0D0 + IRQ 5 (INT 0Dh)
    let mut cfg_alt = make_p20_test_config(false);
    cfg_alt.pc98.enable_mpu98ii = true;
    cfg_alt.pc98.mpu98ii_port = 0xD0D0;
    cfg_alt.pc98.mpu98ii_irq = 5;
    let mut m_alt = Machine::new();
    m_alt.init(cfg_alt);
    m_alt.data_bus.write_port_u8(0x02, 0x00);
    assert_eq!(m_alt.data_bus.read_port_u8(0xE0D2), 0xFF);
    m_alt.data_bus.write_port_u8(0xD0D2, 0xFF);
    assert_eq!(m_alt.data_bus.pic8259_nextintr(), Some(0x0D));
    assert_eq!(m_alt.data_bus.read_port_u8(0xD0D0), 0xFE);
}

#[test]
fn p19_mpu98ii_uart_midi_synthesizes_mixed_audio_if_sf2_present() {
    let sf2_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bin98/sound_font2/2MBGMGSMT.sf2");
    if !sf2_path.is_file() {
        return;
    }

    let mut cfg = make_p20_test_config(false);
    cfg.pc98.enable_mpu98ii = true;
    cfg.pc98.midi_sf2_path = Some(sf2_path);
    let mut m = Machine::new();
    m.init(cfg);
    assert!(m.midi_sf2_error().is_none());

    // Enter UART mode, send GM System On, Program 0, Note On C4 vel 120
    m.data_bus.write_port_u8(0xE0D2, 0x3F);
    assert_eq!(m.data_bus.read_port_u8(0xE0D0), 0xFE);
    for b in [
        0xF0, 0x7E, 0x7F, 0x09, 0x01, 0xF7, 0xC0, 0x00, 0x90, 60, 120,
    ] {
        m.data_bus.write_port_u8(0xE0D0, b);
    }

    let mut events = VecDeque::new();
    let mut peak = 0.0f32;
    for _ in 0..4 {
        m.execute_frame(&mut events);
        let samples = m.drain_audio_samples();
        for s in samples {
            peak = peak.max(s.abs());
        }
    }
    assert!(
        peak > 0.01,
        "Expected audible MIDI output from MPU-PC98II, got peak={peak}"
    );
}

#[test]
fn pc98_default_sound_rom_stub_and_memsw_sw4_defaults() {
    let cfg = make_p20_test_config(true);
    assert!(cfg.pc98.sound_data.is_none());
    assert_eq!(
        cfg.pc98.memsw[3] & 0x08,
        0x08,
        "Default MSW4 bit3 should enable 0xCC000 Sound ROM for PC-9801-86"
    );

    let mut m = Machine::new();
    m.init(cfg);

    // CC00:0000 returns cleanly via RETF (0xCB); unused EPROM space is 0xFF
    assert_eq!(m.data_bus.read8(0xCC000), 0xCB);
    assert_eq!(m.data_bus.read8(0xCC001), 0xFF);
    assert_eq!(m.data_bus.read8(0xCEDFF), 0xFF);
    // CEE0:0000 header maps INT D2h -> CEE0:0008 which returns via IRET (0xCF)
    assert_eq!(m.data_bus.read8(0xCEE00), 0x01);
    assert_eq!(m.data_bus.read8(0xCEE04), 0xD2);
    assert_eq!(m.data_bus.read8(0xCEE06), 0x08);
    assert_eq!(m.data_bus.read8(0xCEE08), 0xCF);
    assert_eq!(m.data_bus.read8(0xCEE09), 0xFF);
}
