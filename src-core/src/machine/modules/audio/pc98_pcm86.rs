// SPDX-License-Identifier: GPL-2.0-or-later
//
// NEC PC-9801-86 32KB FIFO PCM emulation (ports 0xA460..=0xA46E even).
// Behavior referenced from NP2 (`cbus/pcm86io.c`, `sound/pcm86.h`, `sound/pcm86c.c`, `sound/pcm86g.c`).

use crate::types::SAMPLE_RATE;

const PCM86_LOGICALBUF: i32 = 0x8000; // 32 KB logical FIFO
const PCM86_BUFSIZE: usize = 1 << 16; // 64 KB physical ring buffer
const PCM86_BUFMSK: usize = PCM86_BUFSIZE - 1;
const PCM86_DIVBIT: u32 = 10;
const PCM86_DIVENV: i32 = 1 << PCM86_DIVBIT; // 1024
const PCM86_RESCUE: i32 = 20;

/// Sampling rates multiplied by 8 (44100, 33075, 22050, 16537.5, 11025, 8268.75, 5501.25, 4134.375 Hz)
const PCM86_RATE8: [u32; 8] = [
    352_800, 264_600, 176_400, 132_300, 88_200, 66_150, 44_010, 33_075,
];

/// log2(bytes per sample frame) indexed by `(dactrl >> 4) & 7`
const PCM86_BITS: [u8; 8] = [1, 1, 1, 2, 0, 0, 0, 1];

const PCM86_RESCUE_TBL: [i32; 8] = [
    PCM86_RESCUE * 32,
    PCM86_RESCUE * 24,
    PCM86_RESCUE * 16,
    PCM86_RESCUE * 12,
    PCM86_RESCUE * 8,
    PCM86_RESCUE * 6,
    PCM86_RESCUE * 4,
    PCM86_RESCUE * 3,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pcm86Action {
    pub extend_changed: Option<bool>,
    pub schedule_irq_cycles: Option<u64>,
    pub stop_irq_timer: bool,
    pub raise_irq: bool,
    pub clear_irq: bool,
}

#[derive(Debug, Clone)]
pub struct Pc98Pcm86 {
    out_rate: u32,
    cfg_vol: i32,
    divremain: i32,
    div: i32,
    div2: i32,
    smp: i32,
    lastsmp: i32,
    smp_l: i32,
    lastsmp_l: i32,
    smp_r: i32,
    lastsmp_r: i32,

    readpos: usize,
    wrtpos: usize,
    realbuf: i32,
    virbuf: i32,
    rescue: i32,

    fifosize: i32,
    volume: i32,
    vol5: i32,

    lastclock_q6: u64,
    stepclock_q6: u64,
    stepmask: i32,

    fifo: u8,
    extfunc: u8,
    dactrl: u8,
    stepbit: u8,
    reqirq: bool,
    irqflag: bool,
    irq_timer_armed: bool,

    buffer: Box<[u8; PCM86_BUFSIZE]>,
}

impl Default for Pc98Pcm86 {
    fn default() -> Self {
        Self::new()
    }
}

impl Pc98Pcm86 {
    pub fn new() -> Self {
        let buffer: Box<[u8; PCM86_BUFSIZE]> = vec![0u8; PCM86_BUFSIZE]
            .into_boxed_slice()
            .try_into()
            .unwrap();
        let mut pcm = Self {
            out_rate: SAMPLE_RATE as u32,
            cfg_vol: 64,
            divremain: 0,
            div: 0,
            div2: 0,
            smp: 0,
            lastsmp: 0,
            smp_l: 0,
            lastsmp_l: 0,
            smp_r: 0,
            lastsmp_r: 0,
            readpos: 0,
            wrtpos: 0,
            realbuf: 0,
            virbuf: 0,
            rescue: (PCM86_RESCUE * 32) << 2,
            fifosize: 0x80,
            volume: 64 * 15,
            vol5: 15,
            lastclock_q6: 0,
            stepclock_q6: 1,
            stepmask: 3,
            fifo: 0,
            extfunc: 0,
            dactrl: 0x32,
            stepbit: 2,
            reqirq: false,
            irqflag: false,
            irq_timer_armed: false,
            buffer,
        };
        pcm.reset(10_000_000);
        pcm
    }

    pub fn reset(&mut self, cpu_freq_hz: u64) {
        self.divremain = 0;
        self.smp = 0;
        self.lastsmp = 0;
        self.smp_l = 0;
        self.lastsmp_l = 0;
        self.smp_r = 0;
        self.lastsmp_r = 0;
        self.readpos = 0;
        self.wrtpos = 0;
        self.realbuf = 0;
        self.virbuf = 0;
        self.fifosize = 0x80;
        self.dactrl = 0x32;
        self.stepbit = 2;
        self.stepmask = (1 << 2) - 1;
        self.rescue = (PCM86_RESCUE * 32) << 2;
        self.fifo = 0;
        self.extfunc = 0;
        // Default 0 dB (vol5 = 15) so drivers that skip port 0xA466 still output audio;
        // drivers writing 0xA466 (0xA0..0xAF) override immediately.
        self.vol5 = 15;
        self.volume = self.cfg_vol * self.vol5;
        self.lastclock_q6 = 0;
        self.reqirq = false;
        self.irqflag = false;
        self.irq_timer_armed = false;
        self.buffer.fill(0);
        self.set_pcm_rate(0, cpu_freq_hz);
    }

    pub fn on_reset_cycles(&mut self, cpu_cycles: u64) {
        self.lastclock_q6 = cpu_cycles << 6;
    }

    pub fn irq_flag(&self) -> bool {
        self.irqflag
    }

    pub fn set_pcm_rate(&mut self, val: u8, cpu_freq_hz: u64) {
        let rate8 = PCM86_RATE8[(val & 7) as usize];
        let freq = cpu_freq_hz.max(1);
        // stepclock_q6 = (cpu_freq / (rate8 / 8)) * 64 = (cpu_freq << 9) / rate8
        self.stepclock_q6 = ((freq << 9) / rate8 as u64).max(1);
        if self.out_rate != 0 {
            self.div = (((rate8 as u64) << (PCM86_DIVBIT - 3)) / self.out_rate as u64) as i32;
            self.div2 = (((self.out_rate as u64) << (PCM86_DIVBIT + 3)) / rate8 as u64) as i32;
        }
    }

    pub fn on_cpu_freq_changed(&mut self, cpu_freq_hz: u64) {
        let rate_idx = self.fifo & 0x07;
        self.set_pcm_rate(rate_idx, cpu_freq_hz);
    }

    pub fn snapshot_fields(&self) -> (u8, u8, u8, bool, i32) {
        (
            self.fifo,
            self.extfunc,
            self.dactrl,
            self.irqflag,
            self.realbuf,
        )
    }

    fn advance_virtual_clock(&mut self, cpu_cycles: u64) -> u64 {
        let now_q6 = cpu_cycles << 6;
        let mut past_q6 = now_q6.saturating_sub(self.lastclock_q6);
        let step = self.stepclock_q6.max(1);
        if past_q6 >= step {
            let cnt = past_q6 / step;
            self.lastclock_q6 = self.lastclock_q6.saturating_add(cnt * step);
            past_q6 -= cnt * step;
            if (self.fifo & 0x80) != 0 {
                let dec = (cnt.min(0x10_0000) as i32) << self.stepbit;
                self.virbuf -= dec;
                if self.virbuf < 0 {
                    self.virbuf &= self.stepmask;
                }
            }
        }
        past_q6
    }

    fn calc_next_irq_cycles(&self) -> Option<u64> {
        if (self.fifo & 0x80) == 0 || (self.fifo & 0x20) == 0 || !self.reqirq {
            return None;
        }
        let diff = self.virbuf - self.fifosize;
        if diff <= 0 {
            return Some(1);
        }
        let frames = ((diff + self.stepmask) >> self.stepbit).max(1) as u64;
        let cycles = ((frames.saturating_mul(self.stepclock_q6)) >> 6).max(1);
        Some(cycles)
    }

    pub fn intrq(&mut self, cpu_cycles: u64) -> bool {
        if self.irqflag {
            return true;
        }
        if (self.fifo & 0x20) != 0 {
            self.advance_virtual_clock(cpu_cycles);
            if self.reqirq && self.virbuf <= self.fifosize {
                self.reqirq = false;
                self.irqflag = true;
                return true;
            }
        }
        false
    }

    pub fn read_port(&mut self, portnum: u16, cpu_cycles: u64) -> u8 {
        match portnum {
            0xA460 => 0x40 | (self.extfunc & 0x01), // 0x40 = PC-9801-86 board ID
            0xA466 => {
                let past_q6 = self.advance_virtual_clock(cpu_cycles);
                let mut ret = if (past_q6 << 1) >= self.stepclock_q6 {
                    0x01
                } else {
                    0x00
                };
                if self.virbuf >= PCM86_LOGICALBUF {
                    ret |= 0x80; // FIFO full
                } else if self.virbuf == 0 {
                    ret |= 0x40; // FIFO empty
                }
                ret
            }
            0xA468 => {
                let mut ret = self.fifo & !0x10;
                if self.intrq(cpu_cycles) {
                    ret |= 0x10;
                }
                ret
            }
            0xA46A => self.dactrl,
            0xA462 | 0xA464 | 0xA46C | 0xA46E => 0x00,
            _ => 0xFF,
        }
    }

    pub fn write_port(
        &mut self,
        portnum: u16,
        val: u8,
        cpu_cycles: u64,
        cpu_freq_hz: u64,
    ) -> Pcm86Action {
        let mut action = Pcm86Action::default();
        match portnum {
            0xA460 => {
                self.extfunc = val;
                action.extend_changed = Some((val & 0x01) != 0);
            }
            0xA466 => {
                if (val & 0xE0) == 0xA0 {
                    self.vol5 = ((!val) & 0x0F) as i32;
                    self.volume = self.cfg_vol * self.vol5;
                }
            }
            0xA468 => {
                let xchg = self.fifo ^ val;
                // Bit 3 rising edge: FIFO reset
                if (xchg & 0x08) != 0 && (val & 0x08) != 0 {
                    self.readpos = 0;
                    self.wrtpos = 0;
                    self.realbuf = 0;
                    self.virbuf = 0;
                    self.lastclock_q6 = cpu_cycles << 6;
                }
                // Bit 4 falling edge: clear IRQ flag
                if (xchg & 0x10) != 0 && (val & 0x10) == 0 {
                    self.irqflag = false;
                    action.clear_irq = true;
                }
                // Bits 2..0: sampling rate change
                if (xchg & 0x07) != 0 {
                    self.rescue = PCM86_RESCUE_TBL[(val & 7) as usize] << self.stepbit;
                    self.set_pcm_rate(val, cpu_freq_hz);
                }
                self.fifo = val;
                // Bit 7 rising edge: playback start
                if (xchg & 0x80) != 0 && (val & 0x80) != 0 {
                    self.lastclock_q6 = cpu_cycles << 6;
                }
                if let Some(cyc) = self.calc_next_irq_cycles() {
                    self.irq_timer_armed = true;
                    action.schedule_irq_cycles = Some(cyc);
                } else {
                    self.irq_timer_armed = false;
                    action.stop_irq_timer = true;
                }
            }
            0xA46A => {
                if (self.fifo & 0x20) != 0 {
                    self.fifosize = if val != 0xFF {
                        ((val as i32) + 1) << 7
                    } else {
                        0x7FFC
                    };
                } else {
                    self.dactrl = val;
                    self.stepbit = PCM86_BITS[((val >> 4) & 7) as usize];
                    self.stepmask = (1 << self.stepbit) - 1;
                    self.rescue = PCM86_RESCUE_TBL[(self.fifo & 7) as usize] << self.stepbit;
                }
                if let Some(cyc) = self.calc_next_irq_cycles() {
                    self.irq_timer_armed = true;
                    action.schedule_irq_cycles = Some(cyc);
                }
            }
            0xA46C => {
                if self.virbuf < PCM86_LOGICALBUF {
                    self.virbuf += 1;
                }
                self.buffer[self.wrtpos] = val;
                self.wrtpos = (self.wrtpos + 1) & PCM86_BUFMSK;
                self.realbuf += 1;
                let realbuf_limit = PCM86_LOGICALBUF + self.rescue;
                if self.realbuf >= realbuf_limit {
                    self.realbuf -= 4;
                    self.readpos = (self.readpos + 4) & PCM86_BUFMSK;
                }
                let was_req = self.reqirq;
                self.reqirq = true;
                if (!was_req || !self.irq_timer_armed) && (self.fifo & 0xA0) == 0xA0 {
                    if let Some(cyc) = self.calc_next_irq_cycles() {
                        self.irq_timer_armed = true;
                        action.schedule_irq_cycles = Some(cyc);
                    }
                }
            }
            _ => {}
        }
        action
    }

    pub fn on_irq_timer(&mut self, cpu_cycles: u64) -> Pcm86Action {
        let mut action = Pcm86Action {
            stop_irq_timer: true,
            ..Default::default()
        };
        self.irq_timer_armed = false;
        self.advance_virtual_clock(cpu_cycles);
        if self.reqirq && (self.fifo & 0x20) != 0 {
            if self.virbuf <= self.fifosize {
                self.reqirq = false;
                self.irqflag = true;
                action.raise_irq = true;
            } else if let Some(cyc) = self.calc_next_irq_cycles() {
                self.irq_timer_armed = true;
                action.stop_irq_timer = false;
                action.schedule_irq_cycles = Some(cyc);
            }
        }
        action
    }

    #[inline]
    fn get8(&mut self) -> i32 {
        let b = self.buffer[self.readpos & PCM86_BUFMSK] as i8;
        self.readpos = (self.readpos + 1) & PCM86_BUFMSK;
        (b as i32) << 8
    }

    #[inline]
    fn get16_be(&mut self) -> i32 {
        // PC-9801-86 16-bit PCM is signed big-endian (MSB first, LSB second)
        let hi = self.buffer[self.readpos & PCM86_BUFMSK] as i8 as i32;
        let lo = self.buffer[(self.readpos + 1) & PCM86_BUFMSK] as i32;
        self.readpos = (self.readpos + 2) & PCM86_BUFMSK;
        (hi << 8) | lo
    }

    #[inline]
    fn by_volume(&self, s: i64) -> i32 {
        (((s >> 6) * self.volume as i64) >> (PCM86_DIVBIT + 4)) as i32
    }

    fn mix_mono16(&mut self, pcm: &mut [i32], frames: usize, ch_offset: usize) {
        if self.div < PCM86_DIVENV {
            for f in 0..frames {
                if self.divremain < 0 {
                    self.divremain += PCM86_DIVENV;
                    self.realbuf -= 2;
                    if self.realbuf < 0 {
                        self.realbuf += 2;
                        self.divremain = 0;
                        self.smp = 0;
                        self.lastsmp = 0;
                        return;
                    }
                    let dat = self.get16_be();
                    self.lastsmp = self.smp;
                    self.smp = dat;
                }
                let smp = (self.lastsmp as i64 * self.divremain as i64)
                    - (self.smp as i64 * (self.divremain - PCM86_DIVENV) as i64);
                pcm[f * 2 + ch_offset] = pcm[f * 2 + ch_offset].saturating_add(self.by_volume(smp));
                self.divremain -= self.div;
            }
        } else {
            for f in 0..frames {
                let mut smp = self.smp as i64 * (-(self.divremain as i64));
                self.divremain += PCM86_DIVENV;
                loop {
                    self.realbuf -= 2;
                    if self.realbuf < 0 {
                        self.realbuf += 2;
                        self.divremain = 0;
                        self.smp = 0;
                        self.lastsmp = 0;
                        return;
                    }
                    let dat = self.get16_be();
                    self.lastsmp = self.smp;
                    self.smp = dat;
                    if self.divremain > self.div2 {
                        self.divremain -= self.div2;
                        smp += self.smp as i64 * self.div2 as i64;
                    } else {
                        break;
                    }
                }
                smp += self.smp as i64 * self.divremain as i64;
                pcm[f * 2 + ch_offset] = pcm[f * 2 + ch_offset].saturating_add(self.by_volume(smp));
                self.divremain -= self.div2;
            }
        }
    }

    fn mix_stereo16(&mut self, pcm: &mut [i32], frames: usize) {
        if self.div < PCM86_DIVENV {
            for f in 0..frames {
                if self.divremain < 0 {
                    self.divremain += PCM86_DIVENV;
                    self.realbuf -= 4;
                    if self.realbuf < 0 {
                        self.realbuf += 4;
                        self.divremain = 0;
                        self.smp_l = 0;
                        self.smp_r = 0;
                        self.lastsmp_l = 0;
                        self.lastsmp_r = 0;
                        return;
                    }
                    let dl = self.get16_be();
                    self.lastsmp_l = self.smp_l;
                    self.smp_l = dl;
                    let dr = self.get16_be();
                    self.lastsmp_r = self.smp_r;
                    self.smp_r = dr;
                }
                let sl = (self.lastsmp_l as i64 * self.divremain as i64)
                    - (self.smp_l as i64 * (self.divremain - PCM86_DIVENV) as i64);
                let sr = (self.lastsmp_r as i64 * self.divremain as i64)
                    - (self.smp_r as i64 * (self.divremain - PCM86_DIVENV) as i64);
                pcm[f * 2] = pcm[f * 2].saturating_add(self.by_volume(sl));
                pcm[f * 2 + 1] = pcm[f * 2 + 1].saturating_add(self.by_volume(sr));
                self.divremain -= self.div;
            }
        } else {
            for f in 0..frames {
                let mut sl = self.smp_l as i64 * (-(self.divremain as i64));
                let mut sr = self.smp_r as i64 * (-(self.divremain as i64));
                self.divremain += PCM86_DIVENV;
                loop {
                    self.realbuf -= 4;
                    if self.realbuf < 0 {
                        self.realbuf += 4;
                        self.divremain = 0;
                        self.smp_l = 0;
                        self.smp_r = 0;
                        self.lastsmp_l = 0;
                        self.lastsmp_r = 0;
                        return;
                    }
                    let dl = self.get16_be();
                    self.lastsmp_l = self.smp_l;
                    self.smp_l = dl;
                    let dr = self.get16_be();
                    self.lastsmp_r = self.smp_r;
                    self.smp_r = dr;
                    if self.divremain > self.div2 {
                        self.divremain -= self.div2;
                        sl += self.smp_l as i64 * self.div2 as i64;
                        sr += self.smp_r as i64 * self.div2 as i64;
                    } else {
                        break;
                    }
                }
                sl += self.smp_l as i64 * self.divremain as i64;
                sr += self.smp_r as i64 * self.divremain as i64;
                pcm[f * 2] = pcm[f * 2].saturating_add(self.by_volume(sl));
                pcm[f * 2 + 1] = pcm[f * 2 + 1].saturating_add(self.by_volume(sr));
                self.divremain -= self.div2;
            }
        }
    }

    fn mix_mono8(&mut self, pcm: &mut [i32], frames: usize, ch_offset: usize) {
        if self.div < PCM86_DIVENV {
            for f in 0..frames {
                if self.divremain < 0 {
                    self.divremain += PCM86_DIVENV;
                    self.realbuf -= 1;
                    if self.realbuf < 0 {
                        self.realbuf += 1;
                        self.divremain = 0;
                        self.smp = 0;
                        self.lastsmp = 0;
                        return;
                    }
                    let dat = self.get8();
                    self.lastsmp = self.smp;
                    self.smp = dat;
                }
                let smp = (self.lastsmp as i64 * self.divremain as i64)
                    - (self.smp as i64 * (self.divremain - PCM86_DIVENV) as i64);
                pcm[f * 2 + ch_offset] = pcm[f * 2 + ch_offset].saturating_add(self.by_volume(smp));
                self.divremain -= self.div;
            }
        } else {
            for f in 0..frames {
                let mut smp = self.smp as i64 * (-(self.divremain as i64));
                self.divremain += PCM86_DIVENV;
                loop {
                    self.realbuf -= 1;
                    if self.realbuf < 0 {
                        self.realbuf += 1;
                        self.divremain = 0;
                        self.smp = 0;
                        self.lastsmp = 0;
                        return;
                    }
                    let dat = self.get8();
                    self.lastsmp = self.smp;
                    self.smp = dat;
                    if self.divremain > self.div2 {
                        self.divremain -= self.div2;
                        smp += self.smp as i64 * self.div2 as i64;
                    } else {
                        break;
                    }
                }
                smp += self.smp as i64 * self.divremain as i64;
                pcm[f * 2 + ch_offset] = pcm[f * 2 + ch_offset].saturating_add(self.by_volume(smp));
                self.divremain -= self.div2;
            }
        }
    }

    fn mix_stereo8(&mut self, pcm: &mut [i32], frames: usize) {
        if self.div < PCM86_DIVENV {
            for f in 0..frames {
                if self.divremain < 0 {
                    self.divremain += PCM86_DIVENV;
                    self.realbuf -= 2;
                    if self.realbuf < 0 {
                        self.realbuf += 2;
                        self.divremain = 0;
                        self.smp_l = 0;
                        self.smp_r = 0;
                        self.lastsmp_l = 0;
                        self.lastsmp_r = 0;
                        return;
                    }
                    let dl = self.get8();
                    self.lastsmp_l = self.smp_l;
                    self.smp_l = dl;
                    let dr = self.get8();
                    self.lastsmp_r = self.smp_r;
                    self.smp_r = dr;
                }
                let sl = (self.lastsmp_l as i64 * self.divremain as i64)
                    - (self.smp_l as i64 * (self.divremain - PCM86_DIVENV) as i64);
                let sr = (self.lastsmp_r as i64 * self.divremain as i64)
                    - (self.smp_r as i64 * (self.divremain - PCM86_DIVENV) as i64);
                pcm[f * 2] = pcm[f * 2].saturating_add(self.by_volume(sl));
                pcm[f * 2 + 1] = pcm[f * 2 + 1].saturating_add(self.by_volume(sr));
                self.divremain -= self.div;
            }
        } else {
            for f in 0..frames {
                let mut sl = self.smp_l as i64 * (-(self.divremain as i64));
                let mut sr = self.smp_r as i64 * (-(self.divremain as i64));
                self.divremain += PCM86_DIVENV;
                loop {
                    self.realbuf -= 2;
                    if self.realbuf < 0 {
                        self.realbuf += 2;
                        self.divremain = 0;
                        self.smp_l = 0;
                        self.smp_r = 0;
                        self.lastsmp_l = 0;
                        self.lastsmp_r = 0;
                        return;
                    }
                    let dl = self.get8();
                    self.lastsmp_l = self.smp_l;
                    self.smp_l = dl;
                    let dr = self.get8();
                    self.lastsmp_r = self.smp_r;
                    self.smp_r = dr;
                    if self.divremain > self.div2 {
                        self.divremain -= self.div2;
                        sl += self.smp_l as i64 * self.div2 as i64;
                        sr += self.smp_r as i64 * self.div2 as i64;
                    } else {
                        break;
                    }
                }
                sl += self.smp_l as i64 * self.divremain as i64;
                sr += self.smp_r as i64 * self.divremain as i64;
                pcm[f * 2] = pcm[f * 2].saturating_add(self.by_volume(sl));
                pcm[f * 2 + 1] = pcm[f * 2 + 1].saturating_add(self.by_volume(sr));
                self.divremain -= self.div2;
            }
        }
    }

    pub fn mix_pcm(&mut self, pcm: &mut [i32], frames: usize, cpu_cycles: u64) -> Pcm86Action {
        let mut action = Pcm86Action::default();
        if frames == 0 || (self.fifo & 0x80) == 0 || self.div == 0 {
            return action;
        }
        match self.dactrl & 0x70 {
            0x00 | 0x40 => {} // muted
            0x10 => self.mix_mono16(pcm, frames, 1),
            0x20 => self.mix_mono16(pcm, frames, 0),
            0x30 => self.mix_stereo16(pcm, frames),
            0x50 => self.mix_mono8(pcm, frames, 1),
            0x60 => self.mix_mono8(pcm, frames, 0),
            0x70 => self.mix_stereo8(pcm, frames),
            _ => {}
        }

        // Sync virtual FIFO level and catch up rescue drift (NP2 pcm86gen_checkbuf)
        self.advance_virtual_clock(cpu_cycles);
        let bufs = self.realbuf - self.virbuf;
        if bufs < 0 {
            let delta = bufs & !3;
            self.virbuf = (self.virbuf + delta).max(0);
            if self.reqirq && (self.fifo & 0x20) != 0 && self.virbuf <= self.fifosize {
                self.reqirq = false;
                self.irqflag = true;
                action.raise_irq = true;
            }
        } else {
            let excess = bufs - self.rescue;
            if excess > 0 {
                let drop_bytes = excess & !3;
                self.realbuf -= drop_bytes;
                self.readpos = (self.readpos + drop_bytes as usize) & PCM86_BUFMSK;
            }
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm86_fifo_16bit_stereo_playback_and_status_flags() {
        let mut pcm = Pc98Pcm86::new();
        pcm.reset(10_000_000);

        // Board ID check & empty FIFO status
        assert_eq!(pcm.read_port(0xA460, 0), 0x40);
        assert_eq!(pcm.read_port(0xA466, 0) & 0xC0, 0x40); // empty

        // Set 0dB volume, 44.1kHz, 16-bit stereo (dactrl=0x30)
        pcm.write_port(0xA466, 0xA0, 0, 10_000_000);
        pcm.write_port(0xA468, 0x08, 0, 10_000_000); // reset FIFO
        pcm.write_port(0xA468, 0x00, 0, 10_000_000); // release reset, 44.1kHz
        pcm.write_port(0xA46A, 0x30, 0, 10_000_000); // 16-bit stereo

        // Push 128 stereo frames: L = +16384 (0x4000 BE), R = -16384 (0xC000 BE)
        for _ in 0..128 {
            pcm.write_port(0xA46C, 0x40, 0, 10_000_000);
            pcm.write_port(0xA46C, 0x00, 0, 10_000_000);
            pcm.write_port(0xA46C, 0xC0, 0, 10_000_000);
            pcm.write_port(0xA46C, 0x00, 0, 10_000_000);
        }
        assert_eq!(pcm.read_port(0xA466, 0) & 0xC0, 0x00); // neither full nor empty

        // Start playback
        pcm.write_port(0xA468, 0x80, 0, 10_000_000);
        let mut out = vec![0i32; 64 * 2];
        pcm.mix_pcm(&mut out, 64, 15_000);

        let mid_l = out[32 * 2];
        let mid_r = out[32 * 2 + 1];
        assert!(
            mid_l > 5000,
            "Expected positive L 16-bit BE PCM, got {mid_l}"
        );
        assert!(
            mid_r < -5000,
            "Expected negative R 16-bit BE PCM, got {mid_r}"
        );
    }

    #[test]
    fn pcm86_fifo_threshold_irq_and_ack() {
        let mut pcm = Pc98Pcm86::new();
        pcm.reset(10_000_000);

        // Configure 16-bit stereo (4 bytes/frame), 44.1kHz, FIFO IRQ threshold = 128 bytes (val=0)
        pcm.write_port(0xA468, 0x08, 0, 10_000_000);
        pcm.write_port(0xA468, 0x00, 0, 10_000_000);
        pcm.write_port(0xA46A, 0x30, 0, 10_000_000);
        pcm.write_port(0xA468, 0x20, 0, 10_000_000); // enable IRQ mode for 0xA46A threshold
        pcm.write_port(0xA46A, 0x00, 0, 10_000_000); // threshold = 128 bytes

        // Write 256 bytes (64 frames); 32 frames to reach threshold (128 bytes)
        for _ in 0..256 {
            pcm.write_port(0xA46C, 0x10, 0, 10_000_000);
        }
        let act = pcm.write_port(0xA468, 0xA0, 0, 10_000_000); // play + IRQ enable
        let sched = act
            .schedule_irq_cycles
            .expect("Expected FIFO IRQ timer schedule");
        assert!(
            sched > 1000 && sched < 20_000,
            "Unexpected schedule: {sched}"
        );

        // Fire timer after enough cycles have elapsed
        let fire_act = pcm.on_irq_timer(sched + 500);
        assert!(fire_act.raise_irq, "Expected FIFO IRQ to raise");
        assert_eq!(pcm.read_port(0xA468, sched + 500) & 0x10, 0x10);

        // Clear IRQ via falling edge of bit 4 (1 -> 0)
        pcm.write_port(0xA468, 0xB0, sched + 600, 10_000_000);
        let clr_act = pcm.write_port(0xA468, 0xA0, sched + 700, 10_000_000);
        assert!(clr_act.clear_irq);
        assert_eq!(pcm.read_port(0xA468, sched + 700) & 0x10, 0x00);
    }
}
