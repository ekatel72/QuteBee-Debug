// SPDX-License-Identifier: GPL-2.0-or-later
//
// NEC PC-9801-86 Yamaha YM2608 (OPNA) synthesizer core:
// FM 6ch (with LFO AM/PM, Ch3 extended/CSM) + SSG 3ch + Rhythm 6ch (WAV) + Delta-T ADPCM 256KB
// + Timer A / Timer B.
// Behavior referenced from NP2 (`sound/opna.c`, `opntimer.c`, `opngenc.c`, `opngeng.c`,
// `psggenc.c`, `psggeng.c`, `rhythmc.c`, `pcmmix.c`, `adpcmc.c`, `adpcmg.c`, `cbus/board86.c`).

use crate::types::SAMPLE_RATE;

pub const OPNA_CLOCK: f64 = 3_993_600.0;

const OPNCH_MAX: usize = 6;

const FMDIV_BITS: u32 = 10;

const FMDIV_ENT: i32 = 1 << FMDIV_BITS; // 1024

const FMVOL_SFTBIT: u32 = 4;

const SIN_BITS: usize = 10;

const EVC_BITS: usize = 10;

const ENV_BITS: u32 = 16;

const FREQ_BITS: u32 = 21;

const ENVTBL_BIT: u32 = 14;

const SINTBL_BIT: u32 = 15;

const TL_BITS: u32 = FREQ_BITS + 2; // 23

const OPM_OUTSB: u32 = TL_BITS + 2 - 16; // 9

const SIN_ENT: usize = 1 << SIN_BITS; // 1024

const EVC_ENT: usize = 1 << EVC_BITS; // 1024

const EC_ATTACK: i32 = 0;

const EC_DECAY: i32 = (EVC_ENT as i32) << ENV_BITS;

const EC_OFF: i32 = ((2 * EVC_ENT) as i32) << ENV_BITS;

const OPM_ARRATE: f64 = 399_128.0;

const OPM_DRRATE: f64 = 5_514_396.0;

const PSGFREQPADBIT: u32 = 12;

const PSGADDEDBIT: u32 = 3;

const PSGENV_INC: u8 = 15;

const PSGENV_ONESHOT: u8 = 16;

const PSGENV_LASTON: u8 = 32;

const PSGENV_ONECYCLE: u8 = 64;

const ADTIMING_BIT: u32 = 11;

const ADTIMING: i32 = 1 << ADTIMING_BIT; // 2048

const ADPCM_SHIFT: u32 = 3;

const ADPCM_RAM_SIZE: usize = 0x40000; // 256 KB

// YM2608 LFO frequencies (Hz) for register 0x22 bits 2..0
const LFO_FREQ_HZ: [f64; 8] = [3.98, 5.56, 6.02, 6.37, 6.88, 9.63, 48.1, 72.2];

// YM2608 PM (vibrato) quarter-wave depth table: [pms 0..7][step 0..7]
const PM_TABLE: [[i32; 8]; 8] = [
    [0, 0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 1, 1, 1, 1],
    [0, 0, 0, 1, 1, 1, 2, 2],
    [0, 0, 1, 1, 2, 2, 3, 3],
    [0, 0, 1, 2, 2, 2, 3, 4],
    [0, 0, 2, 3, 4, 4, 5, 6],
    [0, 0, 4, 6, 8, 8, 10, 12],
    [0, 0, 8, 12, 16, 16, 20, 24],
];

const fn sc_decay_level(db: i32) -> i32 {
    // EG_STEP = 96.0 / 1024.0 = 0.09375 dB -> 3.0 / EG_STEP = 32
    (db * (32 << ENV_BITS)) + EC_DECAY
}

const DECAY_LEVEL_TABLE: [i32; 16] = [
    sc_decay_level(0),
    sc_decay_level(1),
    sc_decay_level(2),
    sc_decay_level(3),
    sc_decay_level(4),
    sc_decay_level(5),
    sc_decay_level(6),
    sc_decay_level(7),
    sc_decay_level(8),
    sc_decay_level(9),
    sc_decay_level(10),
    sc_decay_level(11),
    sc_decay_level(12),
    sc_decay_level(13),
    sc_decay_level(14),
    sc_decay_level(31),
];

const MULTIPLE_TABLE: [i32; 16] = [1, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24, 26, 28, 30];

const KF_TABLE: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 3, 3, 3, 3, 3, 3];

const DT_TABLE: [u8; 128] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 3, 3, 3, 4, 4, 4, 5, 5, 6, 6, 7, 8, 8, 8, 8,
    1, 1, 1, 1, 2, 2, 2, 2, 2, 3, 3, 3, 4, 4, 4, 5, 5, 6, 6, 7, 8, 8, 9, 10, 11, 12, 13, 14, 16,
    16, 16, 16, 2, 2, 2, 2, 2, 3, 3, 3, 4, 4, 4, 5, 5, 6, 6, 7, 8, 8, 9, 10, 11, 12, 13, 14, 16,
    17, 19, 20, 22, 22, 22, 22,
];

const EXTEND_SLOT: [usize; 4] = [2, 3, 1, 0];

const FM_SLOT: [usize; 4] = [0, 2, 1, 3];

const PSG_ENV_PAT: [u8; 16] = [
    PSGENV_ONESHOT,
    PSGENV_ONESHOT,
    PSGENV_ONESHOT,
    PSGENV_ONESHOT,
    PSGENV_ONESHOT | PSGENV_INC,
    PSGENV_ONESHOT | PSGENV_INC,
    PSGENV_ONESHOT | PSGENV_INC,
    PSGENV_ONESHOT | PSGENV_INC,
    PSGENV_ONECYCLE,
    PSGENV_ONESHOT,
    0,
    PSGENV_ONESHOT | PSGENV_LASTON,
    PSGENV_ONECYCLE | PSGENV_INC,
    PSGENV_ONESHOT | PSGENV_INC | PSGENV_LASTON,
    PSGENV_INC,
    PSGENV_ONESHOT | PSGENV_INC,
];

const ADPCM_DELTA_TABLE: [i32; 8] = [228, 228, 228, 228, 308, 408, 512, 612];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OpnaTimerCmd {
    #[default]
    None,
    Start(u64),
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OpnaTimerAction {
    pub timer_a: OpnaTimerCmd,
    pub timer_b: OpnaTimerCmd,
    pub clear_irq: bool,
}

#[derive(Debug, Clone)]
pub struct Pc98Opna {
    reg: [u8; 0x200],
    addrl: u8,
    addrh: u8,
    last_data: u8,
    status: u8,
    adpcm_mask: u8,
    extend: bool,
    has_adpcm: bool,
    intr_bits: u8, // bits 7..6 of SSG port 0x0E (0xC0 = IRQ12)
    timer_a_running: bool,
    timer_b_running: bool,
    pub opngen: OpnGen,
    pub psg: PsgGen,
    pub rhythm: RhythmGen,
    pub adpcm: AdpcmGen,
}

impl Pc98Opna {
    pub fn new() -> Self {
        let rate = SAMPLE_RATE as u32;
        let mut chip = Self {
            reg: [0; 0x200],
            addrl: 0,
            addrh: 0,
            last_data: 0,
            status: 0,
            adpcm_mask: !0x1C,
            extend: false,
            has_adpcm: false,
            intr_bits: 0xC0,
            timer_a_running: false,
            timer_b_running: false,
            opngen: OpnGen::new(rate, 64),
            psg: PsgGen::new(rate, 64),
            rhythm: RhythmGen::new(rate, 64),
            adpcm: AdpcmGen::new(rate, 64),
        };
        chip.reset(false, 12);
        chip
    }

    pub fn reset(&mut self, has_adpcm: bool, irq: u8) {
        self.reg = [0; 0x200];
        self.addrl = 0;
        self.addrh = 0;
        self.last_data = 0;
        self.status = 0;
        self.adpcm_mask = !0x1C;
        self.extend = false;
        self.has_adpcm = has_adpcm;
        self.intr_bits = Self::irq_to_intr_bits(irq);
        self.timer_a_running = false;
        self.timer_b_running = false;

        self.reg[0x07] = 0xBF;
        self.reg[0x0E] = 0xFF;
        self.reg[0x0F] = 0xFF;
        self.reg[0xFF] = 0x01;
        for bank in 0..2 {
            let base = bank * 0x100;
            self.reg[base + 0x30..base + 0x90].fill(0xFF);
            self.reg[base + 0xB4..base + 0xB8].fill(0xC0);
        }

        self.opngen.reset();
        // Match NP2 board86_reset: 3ch active on reset, ch3..5 stereo flag pre-set
        self.opngen.set_cfg(3, true, 0x38);
        self.psg.reset();
        self.rhythm.reset();
        self.adpcm.reset();
    }

    /// Maps PC-98 IRQ number to SSG Port A (`0x0E`) bits 7..6 (NP2 `opntimer.c` `s_irqtable`).
    pub fn irq_to_intr_bits(irq: u8) -> u8 {
        match irq {
            3 => 0x00,  // INT0
            13 => 0x40, // INT6
            10 => 0x80, // INT41
            _ => 0xC0,  // IRQ12 / INT5 (default)
        }
    }

    pub fn set_extend(&mut self, enable: bool) {
        self.extend = enable;
        if enable {
            self.opngen.set_cfg(6, true, 0x07);
        } else {
            self.opngen.set_cfg(3, false, 0x07);
            self.rhythm.set_reg(0x10, 0xFF);
        }
    }

    pub fn is_extended(&self) -> bool {
        self.extend
    }

    pub fn status(&self) -> u8 {
        self.status
    }

    pub fn timer_a_cycles(&self, cpu_freq_hz: u64) -> u64 {
        let na = ((self.reg[0x24] as u32) << 2) | ((self.reg[0x25] & 0x03) as u32);
        let ticks = 1024 - na;
        (((72.0 * ticks as f64) / OPNA_CLOCK) * cpu_freq_hz as f64)
            .round()
            .max(1.0) as u64
    }

    pub fn timer_b_cycles(&self, cpu_freq_hz: u64) -> u64 {
        let nb = self.reg[0x26] as u32;
        let ticks = 256 - nb;
        (((1152.0 * ticks as f64) / OPNA_CLOCK) * cpu_freq_hz as f64)
            .round()
            .max(1.0) as u64
    }

    pub fn write_addr_lo(&mut self, val: u8) {
        self.addrl = val;
        self.last_data = val;
    }

    pub fn write_data_lo(&mut self, val: u8, cpu_freq_hz: u64) -> OpnaTimerAction {
        self.last_data = val;
        let addr = self.addrl;
        self.write_register(addr, val, cpu_freq_hz)
    }

    pub fn write_addr_hi(&mut self, val: u8) {
        if self.extend {
            self.addrh = val;
            self.last_data = val;
        }
    }

    pub fn write_data_hi(&mut self, val: u8) {
        if self.extend {
            self.last_data = val;
            let addr = self.addrh;
            self.write_ext_register(addr, val);
        }
    }

    pub fn read_status_lo(&self) -> u8 {
        self.status
    }

    pub fn read_data_lo(&self) -> u8 {
        let addr = self.addrl;
        if addr == 0x0E {
            // No joystick pressed (bits 5..0 = 0x3F active-low) | board IRQ bits 7..6
            return 0x3F | self.intr_bits;
        }
        if addr < 0x10 {
            return self.psg.get_reg(addr);
        }
        if addr == 0xFF {
            return 0x01; // YM2608 OPNA ID
        }
        self.last_data
    }

    pub fn read_status_hi(&self) -> u8 {
        if !self.extend {
            return 0xFF;
        }
        let adpcm_st = if self.has_adpcm {
            self.adpcm.status()
        } else {
            self.adpcm_mask & 0x08
        };
        adpcm_st | self.status
    }

    pub fn read_data_hi(&mut self) -> u8 {
        if !self.extend {
            return 0xFF;
        }
        let addr = self.addrh;
        if addr == 0x08 {
            if self.has_adpcm {
                return self.adpcm.read_sample();
            }
            return self.reg[0x108];
        }
        if addr == 0x0F {
            return self.reg[0x10F];
        }
        self.last_data
    }

    pub fn write_register(&mut self, addr: u8, data: u8, cpu_freq_hz: u64) -> OpnaTimerAction {
        self.reg[addr as usize] = data;
        let mut action = OpnaTimerAction::default();

        if addr < 0x10 {
            self.psg.set_reg(addr, data);
        } else if addr < 0x20 {
            self.rhythm.set_reg(addr, data);
        } else if addr < 0x30 {
            match addr {
                0x22 => self.opngen.set_lfo(data),
                0x27 => {
                    self.opngen.set_ch3_mode(data & 0xC0);
                    // Reset Timer A/B status flags
                    self.status &= !((data & 0x30) >> 4);

                    if (data & 0x01) != 0 {
                        if !self.timer_a_running {
                            self.timer_a_running = true;
                            action.timer_a = OpnaTimerCmd::Start(self.timer_a_cycles(cpu_freq_hz));
                        }
                    } else if self.timer_a_running {
                        self.timer_a_running = false;
                        action.timer_a = OpnaTimerCmd::Stop;
                    }

                    if (data & 0x02) != 0 {
                        if !self.timer_b_running {
                            self.timer_b_running = true;
                            action.timer_b = OpnaTimerCmd::Start(self.timer_b_cycles(cpu_freq_hz));
                        }
                    } else if self.timer_b_running {
                        self.timer_b_running = false;
                        action.timer_b = OpnaTimerCmd::Stop;
                    }

                    if (self.status & 0x03) == 0 {
                        action.clear_irq = true;
                    }
                }
                0x28 => {
                    let ch_raw = (data & 0x0F) as usize;
                    let ch_idx = if ch_raw < 3 {
                        Some(ch_raw)
                    } else if (4..7).contains(&ch_raw) {
                        Some(ch_raw - 1)
                    } else {
                        None
                    };
                    if let Some(ch) = ch_idx {
                        self.opngen.key_on(ch, data);
                    }
                }
                _ => {}
            }
        } else if addr < 0xC0 {
            self.opngen.set_reg(0, addr, data);
        }
        action
    }

    pub fn write_ext_register(&mut self, addr: u8, data: u8) {
        self.reg[0x100 + addr as usize] = data;
        if addr < 0x12 {
            if self.has_adpcm {
                self.adpcm.set_reg(addr, data);
            } else if addr == 0x10 && (data & 0x80) == 0 {
                self.adpcm_mask = !(data & 0x1C);
            }
        } else if (0x30..0xC0).contains(&addr) {
            self.opngen.set_reg(3, addr, data);
        }
    }

    /// Called when OPNA Timer A overflows. Returns `(raise_irq, next_period_cycles)`.
    pub fn on_timer_a(&mut self, cpu_freq_hz: u64) -> (bool, u64) {
        let mut raise_irq = false;
        if (self.reg[0x27] & 0x04) != 0 {
            self.status |= 0x01;
            raise_irq = true;
        }
        if (self.reg[0x27] & 0xC0) == 0x80 {
            self.opngen.csm();
        }
        (raise_irq, self.timer_a_cycles(cpu_freq_hz))
    }

    /// Called when OPNA Timer B overflows. Returns `(raise_irq, next_period_cycles)`.
    pub fn on_timer_b(&mut self, cpu_freq_hz: u64) -> (bool, u64) {
        let mut raise_irq = false;
        if (self.reg[0x27] & 0x08) != 0 {
            self.status |= 0x02;
            raise_irq = true;
        }
        (raise_irq, self.timer_b_cycles(cpu_freq_hz))
    }

    pub fn mix_pcm(&mut self, pcm: &mut [i32], frames: usize) {
        self.psg.mix_pcm(pcm, frames);
        self.opngen.mix_pcm(pcm, frames);
        self.rhythm.mix_pcm(pcm, frames);
        if self.has_adpcm {
            self.adpcm.mix_pcm(pcm, frames);
        }
    }

    pub fn snapshot_fields(&self) -> (u8, u8, bool, bool, u8) {
        (
            self.status,
            self.reg[0x27],
            self.timer_a_running,
            self.timer_b_running,
            self.intr_bits,
        )
    }

    pub fn debug_summary(&self) -> String {
        format!(
            "stat={:02X} reg27={:02X} tA={} tB={} intr_bits={:02X}",
            self.status, self.reg[0x27], self.timer_a_running, self.timer_b_running, self.intr_bits,
        )
    }
}

impl Default for Pc98Opna {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone)]
pub struct OpnGen {
    tables: OpnTables,
    playchannels: usize,
    playing: usize,
    outdl: i32,
    outdc: i32,
    outdr: i32,
    calcremain: i32,
    lfo_enable: bool,
    lfo_freq_idx: usize,
    lfo_cnt: u32,
    opnch: [OpnCh; OPNCH_MAX],
}

impl OpnGen {
    pub fn new(sample_rate: u32, vol: u32) -> Self {
        let mut g = Self {
            tables: OpnTables::new(sample_rate, vol),
            playchannels: 3,
            playing: 0,
            outdl: 0,
            outdc: 0,
            outdr: 0,
            calcremain: 0,
            lfo_enable: false,
            lfo_freq_idx: 0,
            lfo_cnt: 0,
            opnch: std::array::from_fn(|_| OpnCh::default()),
        };
        g.reset();
        g
    }

    pub fn reset(&mut self) {
        self.playchannels = 3;
        self.playing = 0;
        self.outdl = 0;
        self.outdc = 0;
        self.outdr = 0;
        self.calcremain = 0;
        self.lfo_enable = false;
        self.lfo_freq_idx = 0;
        self.lfo_cnt = 0;

        for ch in &mut self.opnch {
            *ch = OpnCh::default();
            for slot in &mut ch.slot {
                slot.reset();
            }
        }
        for reg in 0x30u8..0xC0u8 {
            self.set_reg(0, reg, 0xFF);
            self.set_reg(3, reg, 0xFF);
        }
    }

    pub fn set_cfg(&mut self, maxch: usize, stereo: bool, ch_mask: u8) {
        self.playchannels = maxch.min(OPNCH_MAX);
        for (i, ch) in self.opnch.iter_mut().enumerate() {
            if (ch_mask & (1 << i)) != 0 {
                ch.stereo = stereo;
                ch.update_outslot();
            }
        }
    }

    pub fn set_lfo(&mut self, value: u8) {
        self.lfo_enable = (value & 0x08) != 0;
        self.lfo_freq_idx = (value & 0x07) as usize;
        if !self.lfo_enable {
            self.lfo_cnt = 0;
        }
    }

    pub fn set_ch3_mode(&mut self, mode: u8) {
        self.opnch[2].extop = mode & 0xC0;
        self.opnch[2].update_channel(&self.tables);
    }

    pub fn set_reg(&mut self, chbase: usize, reg: u8, value: u8) {
        let chpos = (reg & 3) as usize;
        if chpos == 3 {
            return;
        }
        let ch_idx = chbase + chpos;
        if ch_idx >= OPNCH_MAX {
            return;
        }

        if reg < 0xA0 {
            let slot_idx = FM_SLOT[((reg >> 2) & 3) as usize];
            let tables = &self.tables;
            let ch = &mut self.opnch[ch_idx];
            let slot = &mut ch.slot[slot_idx];
            match reg & 0xF0 {
                0x30 => {
                    // DT1 / MUL
                    slot.multiple = MULTIPLE_TABLE[(value & 0x0F) as usize];
                    slot.detune_idx = ((value >> 4) & 7) as usize;
                    ch.update_channel(tables);
                }
                0x40 => {
                    // TL
                    slot.totallevel = (((!value) & 0x7F) as i32) << (EVC_BITS - 7);
                }
                0x50 => {
                    // KS / AR
                    slot.keyscalerate = ((!value) >> 6) & 3;
                    let ar = (value & 0x1F) as usize;
                    slot.ar_idx = if ar != 0 { Some(ar << 1) } else { None };
                    slot.env_inc_attack = slot.attack_inc(tables, slot.envratio);
                    if slot.env_mode == EnvMode::Attack {
                        slot.env_inc = slot.env_inc_attack;
                    }
                    ch.update_channel(tables);
                }
                0x60 => {
                    // AM-on / D1R
                    slot.am_on = (value & 0x80) != 0;
                    let d1r = (value & 0x1F) as usize;
                    slot.d1r_idx = if d1r != 0 { Some(d1r << 1) } else { None };
                    slot.env_inc_decay1 = slot.decay1_inc(tables, slot.envratio);
                    if slot.env_mode == EnvMode::Decay1 {
                        slot.env_inc = slot.env_inc_decay1;
                    }
                }
                0x70 => {
                    // D2R
                    let d2r = (value & 0x1F) as usize;
                    slot.d2r_idx = if d2r != 0 { Some(d2r << 1) } else { None };
                    slot.env_inc_decay2 = slot.decay2_inc(tables, slot.envratio);
                    if slot.env_mode == EnvMode::Decay2 {
                        slot.env_inc = slot.env_inc_decay2;
                    }
                    ch.update_channel(tables);
                }
                0x80 => {
                    // D1L / RR
                    slot.decaylevel = DECAY_LEVEL_TABLE[(value >> 4) as usize];
                    slot.rr_idx = (((value & 0x0F) as usize) << 2) + 2;
                    slot.env_inc_release = slot.release_inc(tables, slot.envratio);
                    if slot.env_mode == EnvMode::Release {
                        slot.env_inc = slot.env_inc_release;
                        if value == 0xFF {
                            slot.env_mode = EnvMode::Off;
                            slot.env_cnt = EC_OFF;
                            slot.env_end = EC_OFF + 1;
                            slot.env_inc = 0;
                        }
                    }
                }
                0x90 => {
                    // SSG-EG (simplified hold support matching NP2)
                    let v = value & 0x0F;
                    slot.ssgeg1 = v == 0x0B || v == 0x0D;
                    slot.env_inc_decay2 = slot.decay2_inc(tables, slot.envratio);
                    if slot.env_mode == EnvMode::Decay2 {
                        slot.env_inc = slot.env_inc_decay2;
                    }
                    ch.update_channel(tables);
                }
                _ => {}
            }
        } else {
            let tables = &self.tables;
            match reg & 0xFC {
                0xA0 => {
                    let ch = &mut self.opnch[ch_idx];
                    let blk = ch.keyfunc[0] >> 3;
                    let fnum = (((ch.keyfunc[0] & 7) as u16) << 8) | (value as u16);
                    ch.block[0] = blk;
                    ch.fnum[0] = fnum;
                    ch.kcode[0] = (blk << 2) | KF_TABLE[(fnum >> 7) as usize];
                    ch.keynote[0] = (fnum as u32) << (tables.ratebit + blk as u32 + FREQ_BITS - 21);
                    ch.update_channel(tables);
                }
                0xA4 => {
                    self.opnch[ch_idx].keyfunc[0] = value & 0x3F;
                }
                0xA8 => {
                    let ch = &mut self.opnch[chbase + 2];
                    let blk = ch.keyfunc[chpos + 1] >> 3;
                    let fnum = (((ch.keyfunc[chpos + 1] & 7) as u16) << 8) | (value as u16);
                    ch.block[chpos + 1] = blk;
                    ch.fnum[chpos + 1] = fnum;
                    ch.kcode[chpos + 1] = (blk << 2) | KF_TABLE[(fnum >> 7) as usize];
                    ch.keynote[chpos + 1] =
                        (fnum as u32) << (tables.ratebit + blk as u32 + FREQ_BITS - 21);
                    ch.update_channel(tables);
                }
                0xAC => {
                    self.opnch[chbase + 2].keyfunc[chpos + 1] = value & 0x3F;
                }
                0xB0 => {
                    let ch = &mut self.opnch[ch_idx];
                    ch.algorithm = value & 7;
                    let fb = (value >> 3) & 7;
                    ch.feedback = if fb != 0 { 8 - fb } else { 0 };
                    ch.update_outslot();
                }
                0xB4 => {
                    let ch = &mut self.opnch[ch_idx];
                    ch.pan = value & 0xC0;
                    ch.ams = (value >> 4) & 0x03;
                    ch.pms = value & 0x07;
                    ch.update_outslot();
                }
                _ => {}
            }
        }
    }

    pub fn key_on(&mut self, chnum: usize, value: u8) {
        if chnum >= OPNCH_MAX {
            return;
        }
        self.playing += 1;
        let ch = &mut self.opnch[chnum];
        ch.playing |= value >> 4;
        for (i, slot) in ch.slot.iter_mut().enumerate() {
            let bit = 0x10u8 << i;
            if (value & bit) != 0 {
                if (slot.env_mode as u8) <= (EnvMode::Release as u8) {
                    slot.freq_cnt = 0;
                    if i == 0 {
                        ch.op1fb = 0;
                    }
                    slot.env_mode = EnvMode::Attack;
                    slot.env_inc = slot.env_inc_attack;
                    slot.env_cnt = EC_ATTACK;
                    slot.env_end = EC_DECAY;
                }
            } else if (slot.env_mode as u8) > (EnvMode::Release as u8) {
                slot.env_mode = EnvMode::Release;
                if (slot.env_cnt & EC_DECAY) == 0 {
                    let idx = ((slot.env_cnt >> ENV_BITS) as usize).min(EVC_ENT * 2);
                    slot.env_cnt = (self.tables.envcurve[idx] << ENV_BITS) + EC_DECAY;
                }
                slot.env_end = EC_OFF;
                slot.env_inc = slot.env_inc_release;
            }
        }
    }

    pub fn csm(&mut self) {
        self.key_on(2, 0x02);
        self.key_on(2, 0xF2);
    }

    pub fn mix_pcm(&mut self, pcm: &mut [i32], frames: usize) {
        if self.playing == 0 || frames == 0 {
            return;
        }
        const FINAL_SHIFT: u32 = OPM_OUTSB + FMDIV_BITS + 1 - FMVOL_SFTBIT - 8 + 6; // 14
        let calc1024 = self.tables.calc1024;
        let fmvol = self.tables.fmvol as i64;

        for f in 0..frames {
            let mut samp_l = self.outdl as i64;
            let mut samp_r = self.outdr as i64;
            if self.calcremain < FMDIV_ENT {
                samp_l *= self.calcremain as i64;
                samp_r *= self.calcremain as i64;
                self.calcremain = FMDIV_ENT - self.calcremain;
                loop {
                    if self.lfo_enable {
                        self.lfo_cnt = self
                            .lfo_cnt
                            .wrapping_add(self.tables.lfo_inc_table[self.lfo_freq_idx]);
                    }
                    let lfo_step = ((self.lfo_cnt >> 16) & 127) as usize;

                    self.outdc = 0;
                    self.outdl = 0;
                    self.outdr = 0;
                    let mut active = 0usize;
                    for ch_idx in 0..self.playchannels {
                        if (self.opnch[ch_idx].playing & self.opnch[ch_idx].outslot) != 0 {
                            self.calc_channel(ch_idx, lfo_step);
                            active += 1;
                        }
                    }
                    self.playing = active;

                    self.outdl = (self.outdl.wrapping_add(self.outdc)) >> FMVOL_SFTBIT;
                    self.outdr = (self.outdr.wrapping_add(self.outdc)) >> FMVOL_SFTBIT;
                    if self.calcremain > calc1024 {
                        self.calcremain -= calc1024;
                        samp_l += self.outdl as i64 * calc1024 as i64;
                        samp_r += self.outdr as i64 * calc1024 as i64;
                    } else {
                        break;
                    }
                }
                samp_l += self.outdl as i64 * self.calcremain as i64;
                samp_r += self.outdr as i64 * self.calcremain as i64;
                self.calcremain = calc1024 - self.calcremain;
            } else {
                samp_l *= FMDIV_ENT as i64;
                samp_r *= FMDIV_ENT as i64;
                self.calcremain -= FMDIV_ENT;
            }

            let out_l = (((samp_l >> 8) * fmvol) >> FINAL_SHIFT) as i32;
            let out_r = (((samp_r >> 8) * fmvol) >> FINAL_SHIFT) as i32;
            pcm[f * 2] = pcm[f * 2].saturating_add(out_l);
            pcm[f * 2 + 1] = pcm[f * 2 + 1].saturating_add(out_r);
        }
    }

    #[inline]
    fn slot_out(tables: &OpnTables, envout: i32, phase: i32) -> i32 {
        let sin_idx = ((phase as u32) >> (FREQ_BITS as usize - SIN_BITS)) as usize & (SIN_ENT - 1);
        let env_idx = (envout as usize).min(EVC_ENT - 1);
        ((tables.sintable[sin_idx] as i64 * tables.envtable[env_idx] as i64)
            >> (ENVTBL_BIT + SINTBL_BIT - TL_BITS)) as i32
    }

    #[inline]
    fn step_slot_env(
        tables: &OpnTables,
        slot: &mut OpnSlot,
        playing: &mut u8,
        slot_bit: u8,
        pm_delta: i32,
        am_atten: i32,
    ) -> i32 {
        let freq_inc = if pm_delta != 0 {
            slot.freq_inc.wrapping_add((pm_delta * slot.multiple) >> 1)
        } else {
            slot.freq_inc
        };
        slot.freq_cnt = slot.freq_cnt.wrapping_add(freq_inc);
        slot.env_cnt = slot.env_cnt.wrapping_add(slot.env_inc);
        if slot.env_cnt >= slot.env_end {
            match slot.env_mode {
                EnvMode::Attack => {
                    slot.env_mode = EnvMode::Decay1;
                    slot.env_cnt = EC_DECAY;
                    slot.env_end = slot.decaylevel;
                    slot.env_inc = slot.env_inc_decay1;
                }
                EnvMode::Decay1 => {
                    slot.env_mode = EnvMode::Decay2;
                    slot.env_cnt = slot.decaylevel;
                    slot.env_end = EC_OFF;
                    slot.env_inc = slot.env_inc_decay2;
                }
                EnvMode::Release => {
                    slot.env_mode = EnvMode::Off;
                    slot.env_cnt = EC_OFF;
                    slot.env_end = EC_OFF + 1;
                    slot.env_inc = 0;
                    *playing &= !slot_bit;
                }
                EnvMode::Decay2 | EnvMode::Off => {
                    slot.env_cnt = EC_OFF;
                    slot.env_end = EC_OFF + 1;
                    slot.env_inc = 0;
                    *playing &= !slot_bit;
                }
            }
        }
        let curve_idx = ((slot.env_cnt >> ENV_BITS) as usize).min(EVC_ENT * 2);
        let mut envout = slot.totallevel - tables.envcurve[curve_idx];
        if slot.am_on {
            envout -= am_atten;
        }
        envout
    }

    #[inline]
    fn calc_lfo_am_pm(&self, ch: &OpnCh, lfo_step: usize) -> (i32, i32) {
        if !self.lfo_enable {
            return (0, 0);
        }
        let am = if ch.ams == 0 {
            0
        } else {
            let tri = if lfo_step < 64 {
                (lfo_step * 2) as i32
            } else {
                ((127 - lfo_step) * 2) as i32
            };
            match ch.ams {
                1 => tri >> 3, // ~1.4 dB
                2 => tri >> 1, // ~5.9 dB
                _ => tri,      // ~11.8 dB
            }
        };
        let pm = if ch.pms == 0 {
            0
        } else {
            let pm_phase = (lfo_step >> 2) & 31;
            let q = match pm_phase & 15 {
                0..=7 => pm_phase & 7,
                x => 15 - x,
            };
            let mag = PM_TABLE[ch.pms as usize][q];
            let fnum_hi = (ch.fnum[0] >> 4) as i32;
            let delta_fnum = (fnum_hi * mag) >> 5;
            let signed_delta = if pm_phase >= 16 {
                -delta_fnum
            } else {
                delta_fnum
            };
            signed_delta << (self.tables.ratebit + ch.block[0] as u32 + FREQ_BITS - 21)
        };
        (am, pm)
    }

    fn calc_channel(&mut self, ch_idx: usize, lfo_step: usize) {
        let (am, pm) = self.calc_lfo_am_pm(&self.opnch[ch_idx], lfo_step);
        let tables = &self.tables;
        let ch = &mut self.opnch[ch_idx];
        let mut playing = ch.playing;

        let mut fb2: i32 = 0;
        let mut fb3: i32 = 0;
        let mut fb4: i32 = 0;
        let mut ch_out: i32 = 0;

        let env0 = Self::step_slot_env(tables, &mut ch.slot[0], &mut playing, 0x01, pm, am);
        if env0 >= 0 {
            let op1 = if ch.feedback != 0 {
                let prev = ch.op1fb;
                let mod_in = ch.op1fb >> ch.feedback;
                ch.op1fb = Self::slot_out(tables, env0, ch.slot[0].freq_cnt.wrapping_add(mod_in));
                (prev + ch.op1fb) >> 1
            } else {
                Self::slot_out(tables, env0, ch.slot[0].freq_cnt)
            };
            match ch.algorithm {
                0 | 3 | 4 | 6 => fb2 = fb2.wrapping_add(op1),
                1 => fb3 = fb3.wrapping_add(op1),
                2 => fb4 = fb4.wrapping_add(op1),
                5 => {
                    fb2 = op1;
                    fb3 = op1;
                    fb4 = op1;
                }
                _ => ch_out = ch_out.wrapping_add(op1),
            }
        }

        let env1 = Self::step_slot_env(tables, &mut ch.slot[1], &mut playing, 0x02, pm, am);
        if env1 >= 0 {
            let op2 = Self::slot_out(tables, env1, ch.slot[1].freq_cnt.wrapping_add(fb2));
            match ch.algorithm {
                0..=2 => fb3 = fb3.wrapping_add(op2),
                3 => fb4 = fb4.wrapping_add(op2),
                _ => ch_out = ch_out.wrapping_add(op2),
            }
        }

        let env2 = Self::step_slot_env(tables, &mut ch.slot[2], &mut playing, 0x04, pm, am);
        if env2 >= 0 {
            let op3 = Self::slot_out(tables, env2, ch.slot[2].freq_cnt.wrapping_add(fb3));
            match ch.algorithm {
                0..=4 => fb4 = fb4.wrapping_add(op3),
                _ => ch_out = ch_out.wrapping_add(op3),
            }
        }

        let env3 = Self::step_slot_env(tables, &mut ch.slot[3], &mut playing, 0x08, pm, am);
        if env3 >= 0 {
            let op4 = Self::slot_out(tables, env3, ch.slot[3].freq_cnt.wrapping_add(fb4));
            ch_out = ch_out.wrapping_add(op4);
        }

        ch.playing = playing;

        if !ch.stereo {
            self.outdc = self.outdc.wrapping_add(ch_out);
        } else {
            match ch.pan & 0xC0 {
                0xC0 => self.outdc = self.outdc.wrapping_add(ch_out),
                0x80 => self.outdl = self.outdl.wrapping_add(ch_out),
                0x40 => self.outdr = self.outdr.wrapping_add(ch_out),
                _ => {} // Both L/R disabled -> muted
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct PsgGen {
    rate: u32,
    base: u32,
    puchidec: u16,
    volume: [i32; 16],
    reg: [u8; 16],
    tone: [PsgTone; 3],
    noise_freq: u32,
    noise_count: u32,
    noise_lfsr: u32,
    envcnt: u32,
    envmax: u32,
    mixer: u8,
    envmode: u8,
    envvol: u8,
    envvolcnt: i8,
    evol: i32,
    puchicount: u32,
}

impl PsgGen {
    pub fn new(sample_rate: u32, vol: u32) -> Self {
        let rate = sample_rate.max(8000);
        let mut voltbl = [0i32; 16];
        let mut pom = 0x0C00 as f64;
        for i in (1..16).rev() {
            voltbl[i] = pom as i32;
            pom /= 1.41492;
        }
        let mut volume = [0i32; 16];
        for i in 1..16 {
            volume[i] = ((voltbl[i] as i64 * vol as i64) >> (6 + PSGADDEDBIT)) as i32;
        }
        let puchidec = ((rate / 11025) * 2).max(1) as u16;
        // Exact YM2608 SSG base: OPNA_CLOCK / 32 = 124,800 Hz
        let base = ((124_800u64 << (32 - PSGFREQPADBIT - PSGADDEDBIT)) / rate as u64) as u32;

        let mut p = Self {
            rate,
            base,
            puchidec,
            volume,
            reg: [0; 16],
            tone: std::array::from_fn(|_| PsgTone::default()),
            noise_freq: 0,
            noise_count: 0,
            noise_lfsr: 1,
            envcnt: 0,
            envmax: 1,
            mixer: 0,
            envmode: 0,
            envvol: 0,
            envvolcnt: 0,
            evol: 0,
            puchicount: 0,
        };
        p.reset();
        p
    }

    pub fn reset(&mut self) {
        self.reg = [0; 16];
        self.tone = std::array::from_fn(|_| PsgTone::default());
        self.noise_freq = 0;
        self.noise_count = 0;
        self.noise_lfsr = 1;
        self.envcnt = 0;
        self.envmax = 1;
        self.mixer = 0;
        self.envmode = 0;
        self.envvol = 0;
        self.envvolcnt = 0;
        self.evol = 0;
        self.puchicount = 0;

        const DEFTBL: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0xBF, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF];
        for (i, &val) in DEFTBL.iter().enumerate() {
            self.set_reg(i as u8, val);
        }
    }

    pub fn set_reg(&mut self, reg: u8, value: u8) {
        let reg = (reg & 0x0F) as usize;
        self.reg[reg] = value;
        match reg {
            0..=5 => {
                let ch = reg >> 1;
                let period =
                    (self.reg[ch * 2] as u32 | ((self.reg[ch * 2 + 1] as u32) << 8)) & 0x0FFF;
                if period > 9 {
                    self.tone[ch].freq = ((self.base / period) << PSGFREQPADBIT) as i32;
                } else {
                    self.tone[ch].freq = 0;
                }
            }
            6 => {
                let period = ((value & 0x1F) as u32).max(1);
                self.noise_freq = (self.base / period) << PSGFREQPADBIT;
            }
            7 => {
                self.mixer = !value;
                self.puchicount = self.puchidec as u32;
            }
            8..=10 => {
                let ch = reg - 8;
                self.tone[ch].use_env = (value & 0x10) != 0;
                self.tone[ch].vol_idx = (value & 0x0F) as usize;
                self.tone[ch].puchi = self.puchidec;
                self.puchicount = self.puchidec as u32;
            }
            11 | 12 => {
                let ep = (self.reg[11] as u64) | ((self.reg[12] as u64) << 8);
                let envmax = ((self.rate as u64 * ep) / 124_800).max(1) as u32;
                self.envmax = envmax;
            }
            13 => {
                self.envmode = PSG_ENV_PAT[(value & 0x0F) as usize];
                self.envvolcnt = 16;
                self.envcnt = 1;
            }
            _ => {}
        }
    }

    pub fn get_reg(&self, reg: u8) -> u8 {
        self.reg[(reg & 0x0F) as usize]
    }

    pub fn mix_pcm(&mut self, pcm: &mut [i32], mut frames: usize) {
        if (self.mixer & 0x3F) == 0 {
            let limit = frames.min(self.puchicount as usize);
            self.puchicount -= limit as u32;
            frames = limit;
        }
        if frames == 0 {
            return;
        }

        for f in 0..frames {
            if self.envcnt != 0 {
                self.envcnt -= 1;
                if self.envcnt == 0 {
                    self.envvolcnt -= 1;
                    if self.envvolcnt < 0 {
                        if (self.envmode & PSGENV_ONESHOT) != 0 {
                            self.envvol = if (self.envmode & PSGENV_LASTON) != 0 {
                                15
                            } else {
                                0
                            };
                        } else {
                            self.envvolcnt = 15;
                            if (self.envmode & PSGENV_ONECYCLE) == 0 {
                                self.envmode ^= PSGENV_INC;
                            }
                            self.envcnt = self.envmax;
                            self.envvol = ((self.envvolcnt as u8) ^ self.envmode) & 0x0F;
                        }
                    } else {
                        self.envcnt = self.envmax;
                        self.envvol = ((self.envvolcnt as u8) ^ self.envmode) & 0x0F;
                    }
                    self.evol = self.volume[self.envvol as usize];
                }
            }

            let mut mixer = self.mixer;
            let mut noisetbl = 0u32;
            if (mixer & 0x38) != 0 {
                for i in 0..(1 << PSGADDEDBIT) {
                    let (next, overflow) = self.noise_count.overflowing_add(self.noise_freq);
                    self.noise_count = next;
                    if overflow {
                        let feedback = if (self.noise_lfsr & 1) != 0 {
                            0x12000
                        } else {
                            0
                        };
                        self.noise_lfsr = (self.noise_lfsr >> 1) ^ feedback;
                    }
                    noisetbl |= (self.noise_lfsr & 1) << i;
                }
            }

            let mut sum = 0i32;
            for ch in 0..3 {
                let vol = if self.tone[ch].use_env {
                    self.evol
                } else {
                    self.volume[self.tone[ch].vol_idx]
                };
                if vol != 0 {
                    let mut samp = 0i32;
                    match mixer & 0x09 {
                        0 => {
                            if self.tone[ch].puchi != 0 {
                                self.tone[ch].puchi -= 1;
                                samp += vol << PSGADDEDBIT;
                            }
                        }
                        1 => {
                            // Tone only
                            let tone = &mut self.tone[ch];
                            for _ in 0..(1 << PSGADDEDBIT) {
                                tone.count = tone.count.wrapping_add(tone.freq);
                                samp += if tone.count >= 0 { vol } else { -vol };
                            }
                        }
                        8 => {
                            // Noise only
                            let mut n = noisetbl;
                            for _ in 0..(1 << PSGADDEDBIT) {
                                samp += if (n & 1) != 0 { vol } else { -vol };
                                n >>= 1;
                            }
                        }
                        9 => {
                            // Tone + Noise
                            let tone = &mut self.tone[ch];
                            let mut n = noisetbl;
                            for _ in 0..(1 << PSGADDEDBIT) {
                                tone.count = tone.count.wrapping_add(tone.freq);
                                if tone.count >= 0 || (n & 1) != 0 {
                                    samp += vol;
                                } else {
                                    samp -= vol;
                                }
                                n >>= 1;
                            }
                        }
                        _ => {}
                    }
                    sum = sum.saturating_add(samp);
                }
                mixer >>= 1;
            }
            pcm[f * 2] = pcm[f * 2].saturating_add(sum);
            pcm[f * 2 + 1] = pcm[f * 2 + 1].saturating_add(sum);
        }
    }
}

#[derive(Debug, Clone)]
pub struct RhythmGen {
    sample_rate: u32,
    cfg_vol: u32,
    voltbl: [u32; 96],
    total_atten: u8,
    trk_atten: [u8; 6],
    playing: u8,
    tracks: [RhythmTrack; 6],
}

impl RhythmGen {
    pub const WAV_FILENAMES: [&'static str; 6] = [
        "2608_bd.wav",
        "2608_sd.wav",
        "2608_top.wav",
        "2608_hh.wav",
        "2608_tom.wav",
        "2608_rim.wav",
    ];

    pub fn new(sample_rate: u32, cfg_vol: u32) -> Self {
        let mut voltbl = [0u32; 96];
        for (i, item) in voltbl.iter_mut().enumerate() {
            *item = (32768.0 * 2.0f64.powf((i as f64) * -3.0 / 40.0)) as u32;
        }
        let mut r = Self {
            sample_rate: sample_rate.max(8000),
            cfg_vol,
            voltbl,
            total_atten: 0,
            trk_atten: [0; 6],
            playing: 0,
            tracks: std::array::from_fn(|_| RhythmTrack::default()),
        };
        r.update_volumes();
        r
    }

    pub fn reset(&mut self) {
        self.total_atten = 0;
        self.trk_atten = [0; 6];
        self.playing = 0;
        for t in &mut self.tracks {
            t.pos = 0;
            t.pan = 0x03;
        }
        self.update_volumes();
    }

    pub fn load_wav(&mut self, slot: usize, wav_bytes: &[u8]) -> bool {
        if slot >= 6 {
            return false;
        }
        if let Some(resampled) = decode_wav_mono_i16(wav_bytes, self.sample_rate) {
            self.tracks[slot].samples = resampled;
            self.tracks[slot].pos = 0;
            true
        } else {
            false
        }
    }

    pub fn set_reg(&mut self, reg: u8, value: u8) {
        match reg {
            0x10 => {
                for i in 0..6 {
                    let bit = 1u8 << i;
                    if (value & bit) != 0 {
                        if (value & 0x80) != 0 {
                            self.playing &= !bit;
                        } else if !self.tracks[i].samples.is_empty() {
                            self.tracks[i].pos = 0;
                            self.playing |= bit;
                        }
                    }
                }
            }
            0x11 => {
                self.total_atten = (!value) & 0x3F;
                self.update_volumes();
            }
            0x18..=0x1D => {
                let i = (reg - 0x18) as usize;
                self.tracks[i].pan = ((value & 0x80) >> 7) | ((value & 0x40) >> 5);
                self.trk_atten[i] = (!value) & 0x1F;
                let idx = (self.total_atten as usize + self.trk_atten[i] as usize).min(95);
                self.tracks[i].volume = ((self.voltbl[idx] * self.cfg_vol) >> 10) as i32;
            }
            _ => {}
        }
    }

    pub fn mix_pcm(&mut self, pcm: &mut [i32], frames: usize) {
        if self.playing == 0 || frames == 0 {
            return;
        }
        for i in 0..6 {
            let bit = 1u8 << i;
            if (self.playing & bit) == 0 {
                continue;
            }
            let trk = &mut self.tracks[i];
            let pan = trk.pan;
            let vol = trk.volume;
            let total = trk.samples.len();
            if trk.pos >= total {
                self.playing &= !bit;
                continue;
            }
            let avail = (total - trk.pos).min(frames);
            for f in 0..avail {
                let s = ((trk.samples[trk.pos + f] as i32) * vol) >> 12;
                if (pan & 0x01) != 0 {
                    pcm[f * 2] = pcm[f * 2].saturating_add(s);
                }
                if (pan & 0x02) != 0 {
                    pcm[f * 2 + 1] = pcm[f * 2 + 1].saturating_add(s);
                }
            }
            trk.pos += avail;
            if trk.pos >= total {
                self.playing &= !bit;
            }
        }
    }

    fn update_volumes(&mut self) {
        for i in 0..6 {
            let idx = (self.total_atten as usize + self.trk_atten[i] as usize).min(95);
            self.tracks[i].volume = ((self.voltbl[idx] * self.cfg_vol) >> 10) as i32;
        }
    }
}

#[derive(Debug, Clone)]
pub struct AdpcmGen {
    sample_rate: u32,
    cfg_vol: u32,
    reg: [u8; 0x14],
    pos: u32,
    nibble_lo: bool,
    start: u32,
    stop: u32,
    limit: u32,
    level: i32,
    base: u32,
    samp: i32,
    delta: i32,
    remain: i32,
    step: i32,
    out0: i32,
    out1: i32,
    fb: i32,
    pertim: i32,
    status: u8,
    play: u8,
    mask: u8,
    fifopos: usize,
    fifo: [u8; 2],
    buf: Box<[u8; ADPCM_RAM_SIZE]>,
}

impl AdpcmGen {
    pub fn new(sample_rate: u32, cfg_vol: u32) -> Self {
        let buf: Box<[u8; ADPCM_RAM_SIZE]> = vec![0u8; ADPCM_RAM_SIZE]
            .into_boxed_slice()
            .try_into()
            .unwrap();
        let mut ad = Self {
            sample_rate: sample_rate.max(8000),
            cfg_vol,
            reg: [0; 0x14],
            pos: 0,
            nibble_lo: false,
            start: 0,
            stop: 0x60,
            limit: 0x20_0000,
            level: 0,
            base: 0,
            samp: 0,
            delta: 127,
            remain: 0,
            step: 0x80,
            out0: 0,
            out1: 0,
            fb: 0,
            pertim: (1 << (ADTIMING_BIT * 2)) / 0x80,
            status: 0,
            play: 0,
            mask: 0,
            fifopos: 0,
            fifo: [0; 2],
            buf,
        };
        ad.reset();
        ad
    }

    pub fn reset(&mut self) {
        self.reg = [0; 0x14];
        self.pos = 0;
        self.nibble_lo = false;
        self.start = 0;
        self.reg[0x04] = 0x02;
        self.reg[0x05] = 0x00;
        self.reg[0x0C] = 0xFF;
        self.reg[0x0D] = 0xFF;
        self.stop = 0x00_0060;
        self.limit = 0x20_0000;
        self.samp = 0;
        self.delta = 127;
        self.remain = 0;
        self.out0 = 0;
        self.out1 = 0;
        self.fb = 0;
        self.status = 0;
        self.play = 0;
        self.mask = 0;
        self.fifopos = 0;
        self.fifo = [0; 2];
        self.buf.fill(0);
        self.update_step();
    }

    pub fn status(&self) -> u8 {
        ((self.status | 0x08) & self.mask) | self.play
    }

    pub fn set_reg(&mut self, reg: u8, value: u8) {
        let r = reg as usize;
        if r >= self.reg.len() {
            return;
        }
        self.reg[r] = value;
        match reg {
            0x00 => {
                if (value & 0x80) != 0 && self.play == 0 {
                    self.play = 0x20;
                    self.pos = self.start;
                    self.nibble_lo = false;
                    self.samp = 0;
                    self.delta = 127;
                    self.remain = 0;
                }
                if (value & 0x01) != 0 {
                    self.play = 0;
                }
            }
            0x02 | 0x03 => {
                let addr = (u16::from_le_bytes([self.reg[0x02], self.reg[0x03]]) as u32) << 5;
                self.pos = addr;
                self.nibble_lo = false;
                self.start = addr;
            }
            0x04 | 0x05 => {
                let addr = ((u16::from_le_bytes([self.reg[0x04], self.reg[0x05]]) as u32) + 1) << 5;
                self.stop = addr;
            }
            0x08 => {
                if (self.reg[0x00] & 0x60) == 0x60 {
                    self.write_data(value);
                }
            }
            0x09 | 0x0A => {
                self.update_step();
            }
            0x0B => {
                self.level = ((value as u32 * self.cfg_vol) >> 4) as i32;
            }
            0x0C | 0x0D => {
                let addr = ((u16::from_le_bytes([self.reg[0x0C], self.reg[0x0D]]) as u32) + 1) << 5;
                self.limit = addr;
            }
            0x10 => {
                if (value & 0x80) != 0 {
                    self.status = 0;
                } else {
                    self.mask = !(value & 0x1F);
                }
            }
            _ => {}
        }
    }

    pub fn read_sample(&mut self) -> u8 {
        let data = if (self.reg[0x00] & 0x60) == 0x20 {
            let mut pos = self.pos & 0x1F_FFFF;
            let byte = if (self.reg[0x01] & 0x02) == 0 {
                let b = self.buf[(pos >> 3) as usize];
                pos += 8;
                b
            } else {
                let base = ((pos >> 3) & 0x7FFF) as usize;
                let shift = (pos & 7) as u8;
                let bit = 1u8 << shift;
                let mut acc = 0u32;
                for plane in 0..8 {
                    acc |= (((self.buf[base + plane * 0x8000] & bit) >> shift) as u32) << plane;
                }
                pos += 1;
                acc as u8
            };
            if pos == self.stop {
                pos &= 0x1F_FFFF;
                self.status |= 0x04;
            }
            if pos >= self.limit {
                pos = 0;
            }
            self.pos = pos;
            byte
        } else {
            0
        };
        let ret = self.fifo[self.fifopos];
        self.fifo[self.fifopos] = data;
        self.fifopos ^= 1;
        ret
    }

    pub fn mix_pcm(&mut self, pcm: &mut [i32], frames: usize) {
        if frames == 0 || self.play == 0 {
            return;
        }
        let pan_l = (self.reg[0x01] & 0x80) != 0;
        let pan_r = (self.reg[0x01] & 0x40) != 0;
        let mut remain = self.remain;

        if self.step <= ADTIMING {
            let mut f = 0usize;
            while f < frames {
                if remain < 0 {
                    remain += ADTIMING;
                    self.decode_next_nibble();
                    if self.play == 0 {
                        while remain > 0 && f < frames {
                            let s = (self.out0 * remain) >> ADTIMING_BIT;
                            if pan_l {
                                pcm[f * 2] = pcm[f * 2].saturating_add(s);
                            }
                            if pan_r {
                                pcm[f * 2 + 1] = pcm[f * 2 + 1].saturating_add(s);
                            }
                            remain -= self.step;
                            f += 1;
                        }
                        self.out0 = 0;
                        self.out1 = 0;
                        self.fb = 0;
                        self.remain = 0;
                        return;
                    }
                }
                let s = ((self.out0 as i64 * remain as i64)
                    + (self.out1 as i64 * (ADTIMING - remain) as i64))
                    >> ADTIMING_BIT;
                if pan_l {
                    pcm[f * 2] = pcm[f * 2].saturating_add(s as i32);
                }
                if pan_r {
                    pcm[f * 2 + 1] = pcm[f * 2 + 1].saturating_add(s as i32);
                }
                remain -= self.step;
                f += 1;
            }
        } else {
            for f in 0..frames {
                let mut s = if remain > 0 {
                    let mut acc = self.out0 as i64 * (ADTIMING - remain) as i64;
                    while remain > 0 {
                        self.decode_next_nibble();
                        if self.play == 0 {
                            self.out0 = 0;
                            self.out1 = 0;
                            self.fb = 0;
                            self.remain = 0;
                            return;
                        }
                        acc += self.out0 as i64 * remain.min(self.pertim) as i64;
                        remain -= self.pertim;
                    }
                    acc
                } else {
                    self.out0 as i64 * ADTIMING as i64
                };
                remain += ADTIMING;
                s >>= ADTIMING_BIT;
                if pan_l {
                    pcm[f * 2] = pcm[f * 2].saturating_add(s as i32);
                }
                if pan_r {
                    pcm[f * 2 + 1] = pcm[f * 2 + 1].saturating_add(s as i32);
                }
            }
        }
        self.remain = remain;
    }

    fn update_step(&mut self) {
        self.base =
            ((ADTIMING as u64) * ((OPNA_CLOCK as u64) / 72) / (self.sample_rate as u64)) as u32;
        let delta_n = u16::from_le_bytes([self.reg[0x09], self.reg[0x0A]]) as u64;
        let step = (((delta_n * self.base as u64) >> 16) as i32).max(0x80);
        self.step = step;
        self.pertim = (1 << (ADTIMING_BIT * 2)) / step;
        self.level = ((self.reg[0x0B] as u32 * self.cfg_vol) >> 4) as i32;
    }

    fn write_data(&mut self, data: u8) {
        let mut pos = self.pos & 0x1F_FFFF;
        if (self.reg[0x01] & 0x02) == 0 {
            self.buf[(pos >> 3) as usize] = data;
            pos += 8;
        } else {
            let base = ((pos >> 3) & 0x7FFF) as usize;
            let bit = 1u8 << (pos & 7);
            let mask = !bit;
            for plane in 0..8 {
                let idx = base + plane * 0x8000;
                self.buf[idx] &= mask;
                if (data & (1u8 << plane)) != 0 {
                    self.buf[idx] |= bit;
                }
            }
            pos += 1;
        }
        if pos == self.stop {
            pos &= 0x1F_FFFF;
            self.status |= 0x04;
        }
        if pos >= self.limit {
            pos = 0;
        }
        self.pos = pos;
    }

    fn decode_next_nibble(&mut self) {
        let mut pos = self.pos;
        let nibble = if (self.reg[0x01] & 0x02) == 0 {
            let b = self.buf[((pos >> 3) as usize) & 0x3_FFFF];
            let nib = if !self.nibble_lo { b >> 4 } else { b & 0x0F };
            if self.nibble_lo {
                pos += 8;
            }
            self.nibble_lo = !self.nibble_lo;
            nib
        } else {
            let base = ((pos >> 3) & 0x7FFF) as usize;
            let shift = (pos & 7) as u8;
            let bit = 1u8 << shift;
            let mut acc = 0u8;
            if !self.nibble_lo {
                for plane in 0..4 {
                    acc |= ((self.buf[base + (plane + 4) * 0x8000] & bit) >> shift) << plane;
                }
                self.nibble_lo = true;
            } else {
                for plane in 0..4 {
                    acc |= ((self.buf[base + plane * 0x8000] & bit) >> shift) << plane;
                }
                self.nibble_lo = false;
                pos += 1;
            }
            acc
        };

        let dir = (nibble & 0x08) != 0;
        let mag = (nibble & 0x07) as usize;
        let dlt = ((ADPCM_DELTA_TABLE[mag] * self.delta) >> 8).clamp(127, 24000);
        let step_val = (self.delta * ((mag as i32) * 2 + 1)) >> ADPCM_SHIFT;
        self.delta = dlt;

        let samp = if !dir {
            (self.samp + step_val).min(32767)
        } else {
            (self.samp - step_val).max(-32767)
        };
        self.samp = samp;

        if !self.nibble_lo {
            if pos == self.stop {
                if (self.reg[0x00] & 0x10) != 0 {
                    pos = self.start;
                    self.samp = 0;
                    self.delta = 127;
                } else {
                    pos &= 0x1F_FFFF;
                    self.status |= 0x04;
                    self.play = 0;
                }
            } else if pos >= self.limit {
                pos = 0;
            }
        }
        self.pos = pos;

        let scaled = (samp * self.level) >> 11;
        self.out0 = self.out1;
        self.out1 = scaled + self.fb;
        self.fb = scaled >> 1;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
enum EnvMode {
    #[default]
    Off = 0,
    Release = 1,
    Decay2 = 2,
    Decay1 = 3,
    Attack = 4,
}

#[derive(Debug, Clone)]
struct OpnTables {
    calc1024: i32,
    fmvol: i32,
    ratebit: u32,
    sintable: Vec<i32>,
    envtable: Vec<i32>,
    envcurve: Vec<i32>,
    detunetable: [[i32; 32]; 8],
    attacktable: [i32; 94],
    decaytable: [i32; 94],
    lfo_inc_table: [u32; 8],
}

impl OpnTables {
    fn new(sample_rate: u32, vol: u32) -> Self {
        let rate = sample_rate.max(8000);
        let ratebit = if (rate as f64) > (OPNA_CLOCK / 144.0) {
            0
        } else if (rate as f64) > (OPNA_CLOCK / 288.0) {
            1
        } else {
            2
        };

        let calc1024 =
            ((FMDIV_ENT as f64) * ((rate << ratebit) as f64) / (OPNA_CLOCK / 72.0) + 0.5) as i32;
        let fmvol = ((vol * 5) / 4) as i32;

        let eg_step = 96.0 / EVC_ENT as f64;
        let mut envtable = vec![0i32; EVC_ENT];
        for (i, item) in envtable.iter_mut().enumerate() {
            let pom =
                ((1u32 << ENVTBL_BIT) as f64) / 10.0f64.powf(eg_step * (EVC_ENT - i) as f64 / 20.0);
            *item = pom as i32;
        }

        let mut sintable = vec![0i32; SIN_ENT];
        for (i, item) in sintable.iter_mut().enumerate() {
            let pom = (((1u32 << SINTBL_BIT) - 1) as f64)
                * (2.0 * std::f64::consts::PI * (i as f64) / (SIN_ENT as f64)).sin();
            *item = pom as i32;
        }

        let mut envcurve = vec![0i32; EVC_ENT * 2 + 1];
        for i in 0..EVC_ENT {
            let pom = (((EVC_ENT - 1 - i) as f64) / (EVC_ENT as f64)).powi(8) * (EVC_ENT as f64);
            envcurve[i] = pom as i32;
            envcurve[EVC_ENT + i] = i as i32;
        }
        envcurve[EVC_ENT * 2] = EVC_ENT as i32;

        let mut detunetable = [[0i32; 32]; 8];
        let sft = (ratebit as i32) + (FREQ_BITS as i32 - 20);
        for i in 0..4 {
            for j in 0..32 {
                let mut d = DT_TABLE[i * 32 + j] as i32;
                if sft >= 0 {
                    d <<= sft;
                } else {
                    d >>= -sft;
                }
                detunetable[i][j] = d;
                detunetable[i + 4][j] = -d;
            }
        }

        let mut attacktable = [0i32; 94];
        let mut decaytable = [0i32; 94];
        for i in 4..64 {
            let mut freq = ((EVC_ENT as u64) << (ENV_BITS + ratebit)) as f64 * 72.0 / 64.0;
            if i < 60 {
                freq *= 1.0 + (i & 3) as f64 * 0.25;
            }
            freq *= (1u64 << ((i >> 2) - 1)) as f64;
            attacktable[i] = (freq / OPM_ARRATE) as i32;
            decaytable[i] = (freq / OPM_DRRATE) as i32;
        }
        attacktable[62] = EC_DECAY - 1;
        attacktable[63] = EC_DECAY - 1;
        for i in 64..94 {
            attacktable[i] = attacktable[63];
            decaytable[i] = decaytable[63];
        }

        let internal_hz = (OPNA_CLOCK / 72.0) / (1u32 << ratebit) as f64;
        let mut lfo_inc_table = [0u32; 8];
        for (i, &hz) in LFO_FREQ_HZ.iter().enumerate() {
            lfo_inc_table[i] = ((hz * 128.0 / internal_hz) * 65536.0) as u32;
        }

        Self {
            calc1024,
            fmvol,
            ratebit,
            sintable,
            envtable,
            envcurve,
            detunetable,
            attacktable,
            decaytable,
            lfo_inc_table,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct OpnSlot {
    detune_idx: usize,
    totallevel: i32,
    decaylevel: i32,
    ar_idx: Option<usize>,
    d1r_idx: Option<usize>,
    d2r_idx: Option<usize>,
    rr_idx: usize,
    freq_cnt: i32,
    freq_inc: i32,
    multiple: i32,
    keyscalerate: u8,
    env_mode: EnvMode,
    envratio: usize,
    ssgeg1: bool,
    am_on: bool,
    env_cnt: i32,
    env_end: i32,
    env_inc: i32,
    env_inc_attack: i32,
    env_inc_decay1: i32,
    env_inc_decay2: i32,
    env_inc_release: i32,
}

impl OpnSlot {
    fn reset(&mut self) {
        *self = Self {
            detune_idx: 0,
            totallevel: 0,
            decaylevel: DECAY_LEVEL_TABLE[15],
            ar_idx: None,
            d1r_idx: None,
            d2r_idx: None,
            rr_idx: 0,
            freq_cnt: 0,
            freq_inc: 0,
            multiple: MULTIPLE_TABLE[0],
            keyscalerate: 3,
            env_mode: EnvMode::Off,
            envratio: 0,
            ssgeg1: false,
            am_on: false,
            env_cnt: EC_OFF,
            env_end: EC_OFF + 1,
            env_inc: 0,
            env_inc_attack: 0,
            env_inc_decay1: 0,
            env_inc_decay2: 0,
            env_inc_release: 0,
        };
    }

    #[inline]
    fn attack_inc(&self, tables: &OpnTables, evr: usize) -> i32 {
        match self.ar_idx {
            Some(base) => tables.attacktable[(base + evr).min(93)],
            None => 0,
        }
    }

    #[inline]
    fn decay1_inc(&self, tables: &OpnTables, evr: usize) -> i32 {
        match self.d1r_idx {
            Some(base) => tables.decaytable[(base + evr).min(93)],
            None => 0,
        }
    }

    #[inline]
    fn decay2_inc(&self, tables: &OpnTables, evr: usize) -> i32 {
        if self.ssgeg1 {
            return 0;
        }
        match self.d2r_idx {
            Some(base) => tables.decaytable[(base + evr).min(93)],
            None => 0,
        }
    }

    #[inline]
    fn release_inc(&self, tables: &OpnTables, evr: usize) -> i32 {
        tables.decaytable[(self.rr_idx + evr).min(93)]
    }

    #[inline]
    fn refresh_active_env_inc(&mut self) {
        self.env_inc = match self.env_mode {
            EnvMode::Attack => self.env_inc_attack,
            EnvMode::Decay1 => self.env_inc_decay1,
            EnvMode::Decay2 => self.env_inc_decay2,
            EnvMode::Release => self.env_inc_release,
            EnvMode::Off => 0,
        };
    }
}

#[derive(Debug, Clone)]
struct OpnCh {
    slot: [OpnSlot; 4],
    algorithm: u8,
    feedback: u8,
    playing: u8,
    outslot: u8,
    op1fb: i32,
    keynote: [u32; 4],
    keyfunc: [u8; 4],
    kcode: [u8; 4],
    fnum: [u16; 4],
    block: [u8; 4],
    pan: u8,
    ams: u8,
    pms: u8,
    extop: u8,
    stereo: bool,
}

impl OpnCh {
    fn update_outslot(&mut self) {
        self.outslot = match self.algorithm {
            0..=3 => 0x08,
            4 => 0x0A,
            5 | 6 => 0x0E,
            _ => 0x0F,
        };
    }

    fn update_channel(&mut self, tables: &OpnTables) {
        if self.extop == 0 {
            let fc = self.keynote[0] as i32;
            let kc = (self.kcode[0] & 0x1F) as usize;
            for slot in &mut self.slot {
                let det = tables.detunetable[slot.detune_idx][kc];
                slot.freq_inc = (fc.wrapping_add(det).wrapping_mul(slot.multiple)) >> 1;
                let evr = kc >> slot.keyscalerate;
                if slot.envratio != evr {
                    slot.envratio = evr;
                    slot.env_inc_attack = slot.attack_inc(tables, evr);
                    slot.env_inc_decay1 = slot.decay1_inc(tables, evr);
                    slot.env_inc_decay2 = slot.decay2_inc(tables, evr);
                    slot.env_inc_release = slot.release_inc(tables, evr);
                    slot.refresh_active_env_inc();
                }
            }
        } else {
            for (i, slot) in self.slot.iter_mut().enumerate() {
                let s = EXTEND_SLOT[i];
                let fc = self.keynote[s] as i32;
                let kc = (self.kcode[s] & 0x1F) as usize;
                let det = tables.detunetable[slot.detune_idx][kc];
                slot.freq_inc = (fc.wrapping_add(det).wrapping_mul(slot.multiple)) >> 1;
                let evr = kc >> slot.keyscalerate;
                if slot.envratio != evr {
                    slot.envratio = evr;
                    slot.env_inc_attack = slot.attack_inc(tables, evr);
                    slot.env_inc_decay1 = slot.decay1_inc(tables, evr);
                    slot.env_inc_decay2 = slot.decay2_inc(tables, evr);
                    slot.env_inc_release = slot.release_inc(tables, evr);
                    slot.refresh_active_env_inc();
                }
            }
        }
    }
}

impl Default for OpnCh {
    fn default() -> Self {
        Self {
            slot: std::array::from_fn(|_| OpnSlot::default()),
            algorithm: 0,
            feedback: 0,
            playing: 0,
            outslot: 0x08,
            op1fb: 0,
            keynote: [0; 4],
            keyfunc: [0; 4],
            kcode: [0; 4],
            fnum: [0; 4],
            block: [0; 4],
            pan: 0xC0,
            ams: 0,
            pms: 0,
            extop: 0,
            stereo: false,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct PsgTone {
    freq: i32,
    count: i32,
    use_env: bool,
    vol_idx: usize,
    puchi: u16,
}

#[derive(Debug, Clone, Default)]
struct RhythmTrack {
    samples: Vec<i16>,
    pos: usize,
    pan: u8, // bit0 = L, bit1 = R
    volume: i32,
}

/// Decodes a standard PCM RIFF WAVE (8-bit unsigned or 16-bit signed LE, mono or stereo)
/// into mono `i16` samples linearly resampled to `target_rate`.
pub fn decode_wav_mono_i16(bytes: &[u8], target_rate: u32) -> Option<Vec<i16>> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut pos = 12usize;
    let mut audio_fmt = 0u16;
    let mut channels = 0u16;
    let mut src_rate = 0u32;
    let mut bits_per_sample = 0u16;
    let mut data_slice: Option<&[u8]> = None;

    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        pos += 8;
        let end = pos.saturating_add(size).min(bytes.len());
        let chunk = &bytes[pos..end];
        if id == b"fmt " && chunk.len() >= 16 {
            audio_fmt = u16::from_le_bytes([chunk[0], chunk[1]]);
            channels = u16::from_le_bytes([chunk[2], chunk[3]]);
            src_rate = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
            bits_per_sample = u16::from_le_bytes([chunk[14], chunk[15]]);
        } else if id == b"data" {
            data_slice = Some(chunk);
        }
        pos = end + (size & 1);
    }

    let data = data_slice?;
    if audio_fmt != 1 || !(channels == 1 || channels == 2) || src_rate == 0 {
        return None;
    }
    let ch = channels as usize;
    let mut mono = Vec::new();
    match bits_per_sample {
        16 => {
            let frame_bytes = ch * 2;
            let count = data.len() / frame_bytes;
            mono.reserve(count);
            for i in 0..count {
                let off = i * frame_bytes;
                let s0 = i16::from_le_bytes([data[off], data[off + 1]]) as i32;
                let s = if ch == 2 {
                    let s1 = i16::from_le_bytes([data[off + 2], data[off + 3]]) as i32;
                    (s0 + s1) >> 1
                } else {
                    s0
                };
                mono.push(s as i16);
            }
        }
        8 => {
            let count = data.len() / ch;
            mono.reserve(count);
            for i in 0..count {
                let off = i * ch;
                let s0 = ((data[off] as i32) - 128) << 8;
                let s = if ch == 2 {
                    let s1 = ((data[off + 1] as i32) - 128) << 8;
                    (s0 + s1) >> 1
                } else {
                    s0
                };
                mono.push(s as i16);
            }
        }
        _ => return None,
    }

    if mono.is_empty() || src_rate == target_rate {
        return Some(mono);
    }

    let out_len =
        (((mono.len() as u64) * (target_rate as u64)) / (src_rate as u64)).max(1) as usize;
    let mut resampled = Vec::with_capacity(out_len);
    let ratio = src_rate as f64 / target_rate as f64;
    let last = mono.len() - 1;
    for i in 0..out_len {
        let src_pos = i as f64 * ratio;
        let idx = (src_pos as usize).min(last);
        let frac = src_pos - idx as f64;
        let next = (idx + 1).min(last);
        let v = (mono[idx] as f64) * (1.0 - frac) + (mono[next] as f64) * frac;
        resampled.push(v.clamp(i16::MIN as f64, i16::MAX as f64) as i16);
    }
    Some(resampled)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peak_lr(buf: &[i32]) -> (i32, i32) {
        let mut pl = 0i32;
        let mut pr = 0i32;
        for chunk in buf.as_chunks::<2>().0 {
            pl = pl.max(chunk[0].abs());
            pr = pr.max(chunk[1].abs());
        }
        (pl, pr)
    }

    #[test]
    fn opna_fm_keyon_generates_stereo_and_panning() {
        let mut opna = Pc98Opna::new();
        opna.set_extend(true);

        // Configure FM Ch0 (alg 7 = 4 carriers, slot 4 loudest, pan LEFT only)
        opna.write_register(0x3C, 0x01, 10_000_000); // OP4 MUL=1
        opna.write_register(0x4C, 0x00, 10_000_000); // OP4 TL=0 (max)
        opna.write_register(0x5C, 0x1F, 10_000_000); // OP4 AR=31 (instant)
        opna.write_register(0x6C, 0x00, 10_000_000); // OP4 D1R=0
        opna.write_register(0x7C, 0x00, 10_000_000); // OP4 D2R=0
        opna.write_register(0x8C, 0x0F, 10_000_000); // OP4 SL=0, RR=15
        opna.write_register(0xB0, 0x07, 10_000_000); // Alg=7
        opna.write_register(0xB4, 0x80, 10_000_000); // Pan = L only
        opna.write_register(0xA4, 0x22, 10_000_000); // Block 4, Fnum hi
        opna.write_register(0xA0, 0x9A, 10_000_000); // ~440Hz
        opna.write_register(0x28, 0x80, 10_000_000); // Key-ON Ch0 OP4

        let mut buf = vec![0i32; 512 * 2];
        opna.mix_pcm(&mut buf, 512);
        let (pl, pr) = peak_lr(&buf);
        assert!(pl > 1000, "Expected strong left FM output, got {pl}");
        assert_eq!(pr, 0, "Expected zero right output when panned L only");

        // Switch pan to RIGHT only and verify signal moves to R (skip 2-frame resampler tail)
        opna.write_register(0xB4, 0x40, 10_000_000);
        let mut buf2 = vec![0i32; 512 * 2];
        opna.mix_pcm(&mut buf2, 512);
        let (pl2, pr2) = peak_lr(&buf2[4..]);
        assert_eq!(pl2, 0, "Expected zero left output when panned R only");
        assert!(pr2 > 1000, "Expected strong right FM output, got {pr2}");
    }

    #[test]
    fn opna_ssg_tone_and_noise_generates_waveform() {
        let mut opna = Pc98Opna::new();
        assert_eq!(opna.read_data_lo(), 0x00);
        opna.write_addr_lo(0xFF);
        assert_eq!(opna.read_data_lo(), 0x01); // OPNA ID
        opna.write_addr_lo(0x0E);
        assert_eq!(opna.read_data_lo(), 0xFF); // IRQ12 (0xC0) | joy idle (0x3F)

        // SSG Ch A: ~440 Hz (124800 / 284 ≈ 439 Hz), max volume 15
        opna.write_register(0x00, 0x1C, 10_000_000);
        opna.write_register(0x01, 0x01, 10_000_000);
        opna.write_register(0x07, 0xFE, 10_000_000); // Enable Tone A only
        opna.write_register(0x08, 0x0F, 10_000_000); // Vol 15

        let mut buf = vec![0i32; 256 * 2];
        opna.mix_pcm(&mut buf, 256);
        let (pl, pr) = peak_lr(&buf);
        assert!(
            pl > 500 && pr == pl,
            "Expected centered SSG tone: L={pl}, R={pr}"
        );
    }

    #[test]
    fn opna_rhythm_wav_loader_and_adpcm_roundtrip() {
        // Synthesize minimal 16-bit mono 44100Hz WAV with 64 samples of +16000
        let pcm_samples: Vec<i16> = vec![16000i16; 64];
        let data_bytes = (pcm_samples.len() * 2) as u32;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // mono
        wav.extend_from_slice(&44100u32.to_le_bytes());
        wav.extend_from_slice(&(44100u32 * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_bytes.to_le_bytes());
        for s in pcm_samples {
            wav.extend_from_slice(&s.to_le_bytes());
        }

        let mut opna = Pc98Opna::new();
        opna.reset(true, 12);
        opna.set_extend(true);
        assert!(opna.rhythm.load_wav(0, &wav));
        opna.write_register(0x11, 0x3F, 10_000_000); // Rhythm total level max
        opna.write_register(0x18, 0xDF, 10_000_000); // BD L+R max
        opna.write_register(0x10, 0x01, 10_000_000); // Key-ON BD

        let mut rbuf = vec![0i32; 64 * 2];
        opna.mix_pcm(&mut rbuf, 64);
        let (rl, rr) = peak_lr(&rbuf);
        assert!(
            rl > 1000 && rr == rl,
            "Expected BD rhythm PCM: L={rl}, R={rr}"
        );

        // Stop BD rhythm before testing ADPCM independently
        opna.write_register(0x10, 0x81, 10_000_000);

        // ADPCM RAM write + playback smoke test
        opna.write_ext_register(0x00, 0x01); // reset
        opna.write_ext_register(0x01, 0xC0); // L+R, 8-bit RAM
        opna.write_ext_register(0x02, 0x00);
        opna.write_ext_register(0x03, 0x00); // start=0
        opna.write_ext_register(0x04, 0x04);
        opna.write_ext_register(0x05, 0x00); // stop=0x04
        opna.write_ext_register(0x00, 0x60); // memory write mode
        for _ in 0..64 {
            opna.write_ext_register(0x08, 0x77); // positive delta nibbles
        }
        opna.write_ext_register(0x09, 0x00);
        opna.write_ext_register(0x0A, 0x40); // delta-N
        opna.write_ext_register(0x0B, 0xFF); // max level
        opna.write_ext_register(0x00, 0x80); // start playback

        let mut abuf = vec![0i32; 128 * 2];
        opna.mix_pcm(&mut abuf, 128);
        let (al, ar) = peak_lr(&abuf);
        assert!(
            al > 100 && ar == al,
            "Expected ADPCM playback: L={al}, R={ar}"
        );
    }
}
