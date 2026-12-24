// SPDX-License-Identifier: GPL-2.0-or-later
//
// NEC uPD8253C / Intel 8253 Programmable Interval Timer emulation for PC-9801.
// Unified 3-channel state machine with deferred Mode 2/3 reload, 10MHz/8MHz base clock,
// and event-driven ch0 IRQ0 deadline calculation.

use crate::machine::snapshot::{PitChannelSnapshot, PitSnapshot};

use crate::machine::Timing;

/// PC-9801 5/10MHz-series PIT base clock (2.4576 MHz).
pub const PIT_PC98_FREQUENCY_10MHZ: f64 = 2_457_600.0;

/// PC-9801 8MHz-series PIT base clock (1.9968 MHz).
pub const PIT_PC98_FREQUENCY_8MHZ: f64 = 1_996_800.0;

/// Ultrasonic reload threshold on BEEP channel (ch1): matches DOSBox-Staging suppression.
const BEEP_MIN_SQUARE_RELOAD: i32 = 50;

const PC98_BEEP_CHANNEL: usize = 1;

pub struct Pit8253WriteResult {
    pub transitions: Vec<Transition>,
    pub clear_irq0: bool,
}

pub struct Pit8253Response {
    pub i8259_irq: Option<u8>,
    pub transitions: Vec<Transition>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transition {
    pub offset_ms: f32,
    pub state: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PitMode {
    InterruptOnTerminalCount = 0,
    OneShot = 1,
    RateGenerator = 2,
    #[default]
    SquareWave = 3,
    SoftwareStrobe = 4,
    HardwareStrobe = 5,
}

impl PitMode {
    #[inline]
    pub fn from_u8(mode: u8) -> Self {
        match mode & 7 {
            0 => Self::InterruptOnTerminalCount,
            1 => Self::OneShot,
            2 | 6 => Self::RateGenerator,
            3 | 7 => Self::SquareWave,
            4 => Self::SoftwareStrobe,
            _ => Self::HardwareStrobe,
        }
    }

    #[allow(dead_code)]
    #[inline]
    pub fn as_u8(self) -> u8 {
        self as u8
    }
}

#[derive(Debug)]
pub struct Pit8253 {
    channels: [PitChannel; 3],
    last_cpu_cycles: u64,
    cpu_freq: u64,
    base_freq: f64,
    pending_irq0: bool,
    pit_clock_frac: f64,
}

impl Pit8253 {
    pub const PC98_PORTS: &'static [u16] =
        &[0x71, 0x73, 0x75, 0x77, 0x3FD9, 0x3FDB, 0x3FDD, 0x3FDF];

    pub fn new() -> Pit8253 {
        Pit8253 {
            channels: std::array::from_fn(|_| PitChannel::new()),
            last_cpu_cycles: 0,
            cpu_freq: 0,
            base_freq: PIT_PC98_FREQUENCY_10MHZ,
            pending_irq0: false,
            pit_clock_frac: 0.0,
        }
    }

    /// Initializes PC-9801 PIT defaults. Event-driven scheduling for ch0 is registered by `DataBus`.
    pub fn init(&mut self, timing: &mut Timing) {
        let base_freq = self.base_freq;
        *self = Pit8253::new();
        self.base_freq = base_freq;
        self.cpu_freq = timing.freq();
        self.last_cpu_cycles = timing.cycles();

        // ch0: system timer (mode 3, reload = 0x10000)
        self.channels[0].write_control(3, PitMode::SquareWave, 0.0, None);
        self.channels[0].apply_loaded_count(0x1_0000, false, 0.0, None);

        // ch1: BEEP (mode 3, ~2000Hz: 2.4576MHz / 1229 or 1.9968MHz / 998)
        let beep_reload = if (self.base_freq - PIT_PC98_FREQUENCY_8MHZ).abs() < 1.0 {
            998
        } else {
            1229
        };
        self.channels[1].write_control(3, PitMode::SquareWave, 0.0, None);
        self.channels[1].apply_loaded_count(beep_reload, true, 0.0, None);

        // ch2: RS-232C baud clock (mode 3, inactive until configured)
        self.channels[2].write_control(3, PitMode::SquareWave, 0.0, None);
        self.channels[2].active = false;
    }

    pub fn set_cpu_freq(&mut self, cpu_freq: u64) {
        self.cpu_freq = cpu_freq.max(1);
    }

    pub fn set_base_freq_8mhz(&mut self, is_8mhz: bool) {
        self.base_freq = if is_8mhz {
            PIT_PC98_FREQUENCY_8MHZ
        } else {
            PIT_PC98_FREQUENCY_10MHZ
        };
    }

    #[allow(dead_code)]
    #[inline]
    pub fn base_freq(&self) -> f64 {
        self.base_freq
    }

    #[cfg(test)]
    pub fn set_gate(&mut self, channel: usize, high: bool, cpu_cycles: u64) -> Vec<Transition> {
        let window_start = self.last_cpu_cycles;
        let mut transitions = self.advance_to(cpu_cycles);
        if channel < 3 {
            let offset_ms = self.elapsed_ms_since(window_start, cpu_cycles);
            let out = if channel == PC98_BEEP_CHANNEL {
                Some(&mut transitions)
            } else {
                None
            };
            self.channels[channel].set_gate(high, offset_ms, out);
        }
        transitions
    }

    /// Computes the exact absolute CPU cycle when ch0 will next trigger IRQ0.
    /// Used by `DataBus` to schedule `TimerCalleeId::I8253` as an event-driven OneShot timer.
    pub fn next_irq0_cycle(&self, now_cpu_cycles: u64) -> Option<u64> {
        if self.cpu_freq == 0 || self.base_freq <= 0.0 {
            return None;
        }
        if self.pending_irq0 {
            return Some(now_cpu_cycles);
        }
        let rem_pit = self.channels[0].pit_clocks_until_next_irq()?;
        // Account for any already-elapsed cycles since `last_cpu_cycles` and fractional carry.
        let elapsed_since_sync = now_cpu_cycles.saturating_sub(self.last_cpu_cycles) as f64;
        let already_pit =
            elapsed_since_sync * (self.base_freq / self.cpu_freq as f64) + self.pit_clock_frac;
        let needed_pit = (rem_pit as f64 - already_pit).max(0.0);
        if needed_pit <= 0.0 {
            return Some(now_cpu_cycles.saturating_add(1));
        }
        // `ceil()` guarantees that at `target_cycle`, `pit_clocks >= rem_pit` on the first wake.
        let delta_cpu = (needed_pit * (self.cpu_freq as f64 / self.base_freq)).ceil() as u64;
        Some(now_cpu_cycles.saturating_add(delta_cpu.max(1)))
    }

    pub fn tick(&mut self, cpu_cycles: u64) -> Pit8253Response {
        let transitions = self.advance_to(cpu_cycles);
        let i8259_irq = if self.pending_irq0 {
            self.pending_irq0 = false;
            Some(0)
        } else {
            None
        };
        Pit8253Response {
            i8259_irq,
            transitions,
        }
    }

    pub fn sync_pit2_to(&mut self, cpu_cycles: u64) -> Vec<Transition> {
        self.advance_to(cpu_cycles)
    }

    pub fn write(&mut self, portnum: u16, value: u8, cpu_cycles: u64) -> Pit8253WriteResult {
        let reg = ((portnum >> 1) & 3) as usize;
        self.write_reg(reg, value, cpu_cycles)
    }

    pub fn read(&mut self, portnum: u16, cpu_cycles: u64) -> u8 {
        let reg = ((portnum >> 1) & 3) as usize;
        self.read_reg(reg, cpu_cycles)
    }

    pub fn reset_cpu_cycles(&mut self, cpu_cycles: u64) {
        self.last_cpu_cycles = cpu_cycles;
    }

    pub fn snapshot(&self) -> PitSnapshot {
        let ch_snap = |c: &PitChannel| PitChannelSnapshot {
            reload: c.reload.max(0) as u32,
            pending_reload: c.pending_reload.max(0) as u32,
            counter: c.counter,
            latch: c.latch,
            mode: c.mode.as_u8(),
            rl_mode: c.rl_mode,
            rw_flipflop: c.rw_flipflop,
            latched: u8::from(c.latched),
            output: u8::from(c.output),
            gate: u8::from(c.gate),
            active: u8::from(c.active),
            fired: u8::from(c.fired),
            waiting_trigger: u8::from(c.waiting_trigger),
            waiting_initial_load: u8::from(c.waiting_initial_load),
        };
        PitSnapshot {
            channels: [
                ch_snap(&self.channels[0]),
                ch_snap(&self.channels[1]),
                ch_snap(&self.channels[2]),
            ],
            base_freq_hz: self.base_freq,
            cpu_freq_hz: self.cpu_freq,
            is_8mhz: u8::from((self.base_freq - PIT_PC98_FREQUENCY_8MHZ).abs() < 1.0),
            _pad: [0; 7],
        }
    }

    pub fn debug_summary(&self) -> String {
        let c0 = &self.channels[0];
        let c1 = &self.channels[1];
        let c2 = &self.channels[2];
        format!(
            "base={:.0}Hz pending_irq0={} \
             ch0(act={} mode={} cnt={} rld={} pend={} out={} gate={} wait={} fired={}) \
             ch1(act={} mode={} cnt={} rld={} pend={} out={}) \
             ch2(act={} mode={} cnt={} rld={})",
            self.base_freq,
            self.pending_irq0,
            c0.active as u8,
            c0.mode.as_u8(),
            c0.current_count_now(),
            c0.reload,
            c0.pending_reload,
            c0.output as u8,
            c0.gate,
            c0.waiting_trigger,
            c0.fired,
            c1.active as u8,
            c1.mode.as_u8(),
            c1.current_count_now(),
            c1.reload,
            c1.pending_reload,
            c1.output as u8,
            c2.active as u8,
            c2.mode.as_u8(),
            c2.current_count_now(),
            c2.reload,
        )
    }

    #[inline]
    fn elapsed_ms_since(&self, start_cycle: u64, end_cycle: u64) -> f32 {
        if self.cpu_freq == 0 {
            0.0
        } else {
            (end_cycle.saturating_sub(start_cycle) as f64 / self.cpu_freq as f64 * 1000.0) as f32
        }
    }

    /// Advances all 3 channels strictly up to `cpu_cycles`, returning ch1 (BEEP) transitions
    /// with offsets relative to the previous `last_cpu_cycles`.
    fn advance_to(&mut self, cpu_cycles: u64) -> Vec<Transition> {
        let elapsed_cpu = cpu_cycles.saturating_sub(self.last_cpu_cycles);
        self.last_cpu_cycles = cpu_cycles;
        if self.cpu_freq == 0 || elapsed_cpu == 0 {
            return Vec::new();
        }

        let start_frac = self.pit_clock_frac;
        let exact_clocks =
            elapsed_cpu as f64 * (self.base_freq / self.cpu_freq as f64) + start_frac;
        let pit_clocks = exact_clocks.floor() as i64;
        self.pit_clock_frac = exact_clocks - pit_clocks as f64;

        let mut transitions = Vec::new();
        if pit_clocks <= 0 {
            return transitions;
        }

        let ms_per_pit_tick = 1000.0 / self.base_freq;
        for (idx, ch) in self.channels.iter_mut().enumerate() {
            let out = if idx == PC98_BEEP_CHANNEL {
                Some(&mut transitions)
            } else {
                None
            };
            let fired = ch.advance(pit_clocks, start_frac, ms_per_pit_tick, out);
            if idx == 0 && fired {
                self.pending_irq0 = true;
            }
        }
        transitions
    }

    fn write_reg(&mut self, reg: usize, value: u8, cpu_cycles: u64) -> Pit8253WriteResult {
        let window_start = self.last_cpu_cycles;
        let mut transitions = self.advance_to(cpu_cycles);
        let write_offset_ms = self.elapsed_ms_since(window_start, cpu_cycles);
        let mut clear_irq0 = false;

        match reg {
            0..=2 => {
                let is_beep = reg == PC98_BEEP_CHANNEL;
                let ch = &mut self.channels[reg];
                let loaded_val: Option<i32> = match ch.rl_mode {
                    1 => Some(value as i32),
                    2 => Some((value as i32) << 8),
                    3 => {
                        let res = if ch.rw_flipflop == 0 {
                            ch.write_latch_lo = value;
                            None
                        } else {
                            Some((ch.write_latch_lo as i32) | ((value as i32) << 8))
                        };
                        ch.rw_flipflop ^= 1;
                        res
                    }
                    _ => None,
                };
                if let Some(raw) = loaded_val {
                    if reg == 0 {
                        self.pending_irq0 = false;
                        clear_irq0 = true;
                    }
                    let out = if is_beep {
                        Some(&mut transitions)
                    } else {
                        None
                    };
                    self.channels[reg].apply_loaded_count(raw, is_beep, write_offset_ms, out);
                }
            }
            3 => {
                let sel = (value >> 6) as usize;
                if sel == 3 {
                    // 8254 Read-Back command (not present on PC-9801 uPD8253C).
                    return Pit8253WriteResult {
                        transitions,
                        clear_irq0,
                    };
                }
                let rl = (value >> 4) & 3;
                if rl == 0 {
                    let ch = &mut self.channels[sel];
                    if !ch.latched {
                        ch.latch = ch.current_count_now();
                        ch.latched = true;
                        ch.rw_flipflop = 0;
                    }
                } else {
                    let mode = PitMode::from_u8((value >> 1) & 7);
                    if sel == 0 {
                        self.pending_irq0 = false;
                        clear_irq0 = true;
                    }
                    let out = if sel == PC98_BEEP_CHANNEL {
                        Some(&mut transitions)
                    } else {
                        None
                    };
                    self.channels[sel].write_control(rl, mode, write_offset_ms, out);
                }
            }
            _ => {}
        }

        Pit8253WriteResult {
            transitions,
            clear_irq0,
        }
    }

    fn read_reg(&mut self, reg: usize, cpu_cycles: u64) -> u8 {
        if reg >= 3 {
            return 0xFF;
        }
        let extra_pit_clocks = if self.cpu_freq != 0 && cpu_cycles > self.last_cpu_cycles {
            let elapsed_cpu = cpu_cycles - self.last_cpu_cycles;
            let exact =
                elapsed_cpu as f64 * (self.base_freq / self.cpu_freq as f64) + self.pit_clock_frac;
            exact.floor() as i64
        } else {
            0
        };

        let ch = &mut self.channels[reg];
        let value = if ch.latched {
            ch.latch
        } else {
            ch.current_count_with_extra(extra_pit_clocks)
        };

        match ch.rl_mode {
            1 => {
                ch.latched = false;
                value as u8
            }
            2 => {
                ch.latched = false;
                (value >> 8) as u8
            }
            _ => {
                if ch.rw_flipflop == 0 {
                    ch.rw_flipflop = 1;
                    value as u8
                } else {
                    ch.rw_flipflop = 0;
                    ch.latched = false;
                    (value >> 8) as u8
                }
            }
        }
    }
}

impl Default for Pit8253 {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone)]
struct PitChannel {
    mode: PitMode,
    rl_mode: u8,
    rw_flipflop: u8,
    write_latch_lo: u8,
    latch: u16,
    latched: bool,
    /// Current active period count (`1..=65536`).
    reload: i32,
    /// Deferred reload count applied at the next period / half-period boundary (`1..=65536`).
    pending_reload: i32,
    /// Mode 0/1/2/4/5: current countdown value (`0..=65536`).
    /// Mode 3: remaining PIT clocks in the current half-period (`1..=32768`).
    counter: i32,
    /// Mode 3 current half-period lengths (`half_high = (reload + 1) / 2`, `half_low = reload / 2`).
    half_high: i32,
    half_low: i32,
    /// True while ch1 Mode 3 oscillation is suppressed due to ultrasonic reload (< 50).
    ultrasonic_muted: bool,
    /// Output pin level (`true` = HIGH, `false` = LOW).
    output: bool,
    /// Gate input pin level.
    gate: bool,
    gate_prev: bool,
    /// Counting engine active flag.
    active: bool,
    /// One-shot / terminal-count already fired flag (Modes 0, 1, 4, 5).
    fired: bool,
    /// Waiting for rising GATE edge (Modes 1, 5).
    waiting_trigger: bool,
    /// Waiting for initial count write after control word (Modes 1, 2, 3, 5).
    waiting_initial_load: bool,
}

impl PitChannel {
    fn new() -> Self {
        Self {
            mode: PitMode::SquareWave,
            rl_mode: 3,
            rw_flipflop: 0,
            write_latch_lo: 0,
            latch: 0,
            latched: false,
            reload: 0x1_0000,
            pending_reload: 0x1_0000,
            counter: 0x8000,
            half_high: 0x8000,
            half_low: 0x8000,
            ultrasonic_muted: false,
            output: true,
            gate: true,
            gate_prev: true,
            active: false,
            fired: false,
            waiting_trigger: false,
            waiting_initial_load: true,
        }
    }

    #[inline]
    fn normalize_reload(raw: i32) -> i32 {
        let masked = raw & 0xFFFF;
        if masked == 0 {
            0x1_0000
        } else {
            masked
        }
    }

    #[inline]
    fn calc_halves(reload: i32) -> (i32, i32) {
        let r = reload.max(1);
        let hi = (r + 1) / 2;
        let lo = (r / 2).max(1);
        (hi, lo)
    }

    #[inline]
    fn is_gated_mode(&self) -> bool {
        matches!(
            self.mode,
            PitMode::InterruptOnTerminalCount
                | PitMode::RateGenerator
                | PitMode::SquareWave
                | PitMode::SoftwareStrobe
        )
    }

    #[inline]
    fn emit(&mut self, state: bool, offset_ms: f32, out: Option<&mut Vec<Transition>>) {
        if self.output == state {
            return;
        }
        self.output = state;
        if let Some(vec) = out {
            vec.push(Transition { offset_ms, state });
        }
    }

    fn write_control(
        &mut self,
        rl_mode: u8,
        mode: PitMode,
        offset_ms: f32,
        out: Option<&mut Vec<Transition>>,
    ) {
        self.rl_mode = rl_mode;
        self.mode = mode;
        self.latched = false;
        self.rw_flipflop = 0;
        self.active = false;
        self.fired = false;
        self.waiting_trigger = false;
        self.waiting_initial_load = true;
        self.ultrasonic_muted = false;

        match mode {
            PitMode::InterruptOnTerminalCount => {
                self.emit(false, offset_ms, out);
            }
            PitMode::OneShot
            | PitMode::RateGenerator
            | PitMode::SquareWave
            | PitMode::SoftwareStrobe
            | PitMode::HardwareStrobe => {
                self.emit(true, offset_ms, out);
            }
        }
    }

    fn apply_loaded_count(
        &mut self,
        raw_count: i32,
        is_beep_ch: bool,
        offset_ms: f32,
        out: Option<&mut Vec<Transition>>,
    ) {
        let count = Self::normalize_reload(raw_count);
        self.pending_reload = count;

        match self.mode {
            PitMode::InterruptOnTerminalCount => {
                self.reload = count;
                self.counter = count;
                self.fired = false;
                self.waiting_initial_load = false;
                self.active = true;
                self.emit(false, offset_ms, out);
            }
            PitMode::OneShot | PitMode::HardwareStrobe => {
                self.reload = count;
                self.fired = false;
                if self.waiting_initial_load {
                    self.waiting_initial_load = false;
                    self.waiting_trigger = true;
                    self.active = false;
                    self.counter = count;
                }
            }
            PitMode::RateGenerator => {
                if self.waiting_initial_load || !self.active {
                    self.reload = count;
                    self.counter = count;
                    self.waiting_initial_load = false;
                    self.fired = false;
                    self.active = true;
                    self.emit(true, offset_ms, out);
                }
                // If already active, `pending_reload` is latched and takes effect at next period boundary.
            }
            PitMode::SquareWave => {
                if is_beep_ch && count < BEEP_MIN_SQUARE_RELOAD {
                    if self.active && !self.output {
                        self.output = true;
                    }
                    self.active = false;
                    self.ultrasonic_muted = true;
                    return;
                }
                let was_muted = self.ultrasonic_muted;
                self.ultrasonic_muted = false;
                if self.waiting_initial_load || !self.active {
                    let (hi, lo) = Self::calc_halves(count);
                    self.reload = count;
                    self.half_high = hi;
                    self.half_low = lo;
                    self.waiting_initial_load = false;
                    self.fired = false;
                    if !was_muted {
                        self.counter = hi;
                        self.emit(true, offset_ms, out);
                    } else {
                        self.counter = self.counter.clamp(1, hi.max(lo));
                    }
                    self.active = true;
                }
                // If already active, `pending_reload` takes effect at the next half-period boundary.
            }
            PitMode::SoftwareStrobe => {
                self.reload = count;
                self.counter = count;
                self.fired = false;
                self.waiting_initial_load = false;
                self.active = true;
                self.emit(true, offset_ms, out);
            }
        }
    }

    #[cfg(test)]
    fn set_gate(&mut self, high: bool, offset_ms: f32, out: Option<&mut Vec<Transition>>) {
        let rising = !self.gate && high;
        let falling = self.gate && !high;
        self.gate = high;
        self.gate_prev = high;

        match self.mode {
            PitMode::InterruptOnTerminalCount | PitMode::SoftwareStrobe => {}
            PitMode::OneShot => {
                if rising && !self.waiting_initial_load {
                    self.reload = self.pending_reload;
                    self.counter = self.reload;
                    self.fired = false;
                    self.waiting_trigger = false;
                    self.active = true;
                    self.emit(false, offset_ms, out);
                }
            }
            PitMode::HardwareStrobe => {
                if rising && !self.waiting_initial_load {
                    self.reload = self.pending_reload;
                    self.counter = self.reload;
                    self.fired = false;
                    self.waiting_trigger = false;
                    self.active = true;
                    self.emit(true, offset_ms, out);
                }
            }
            PitMode::RateGenerator => {
                if falling {
                    self.emit(true, offset_ms, out);
                } else if rising && !self.waiting_initial_load {
                    self.reload = self.pending_reload;
                    self.counter = self.reload;
                    self.active = true;
                    self.emit(true, offset_ms, out);
                }
            }
            PitMode::SquareWave => {
                if falling {
                    self.emit(true, offset_ms, out);
                } else if rising && !self.waiting_initial_load && !self.ultrasonic_muted {
                    let (hi, lo) = Self::calc_halves(self.pending_reload);
                    self.reload = self.pending_reload;
                    self.half_high = hi;
                    self.half_low = lo;
                    self.counter = hi;
                    self.active = true;
                    self.emit(true, offset_ms, out);
                }
            }
        }
    }

    /// Advances this channel by `pit_clocks` PIT input clocks.
    /// Returns `true` if a terminal/rising IRQ0 event occurred during this span.
    fn advance(
        &mut self,
        pit_clocks: i64,
        start_frac: f64,
        ms_per_pit_tick: f64,
        mut out: Option<&mut Vec<Transition>>,
    ) -> bool {
        if pit_clocks <= 0 {
            return false;
        }
        // Handle deferred Mode 1 / 5 rising-edge gate trigger if gate_prev was explicitly manipulated in tests.
        if matches!(self.mode, PitMode::OneShot | PitMode::HardwareStrobe)
            && !self.gate_prev
            && self.gate
            && self.waiting_trigger
        {
            self.reload = self.pending_reload;
            self.counter = self.reload;
            self.fired = false;
            self.waiting_trigger = false;
            self.active = true;
            let start_out = self.mode == PitMode::HardwareStrobe;
            self.emit(start_out, 0.0, out.as_deref_mut());
        }
        self.gate_prev = self.gate;

        if !self.active || (!self.gate && self.is_gated_mode()) {
            return false;
        }

        let tick_offset_ms =
            |k: i64| -> f32 { ((k as f64 - start_frac).max(0.0) * ms_per_pit_tick) as f32 };

        let mut irq_fired = false;

        match self.mode {
            PitMode::InterruptOnTerminalCount => {
                let next = self.counter as i64 - pit_clocks;
                if next <= 0 {
                    if !self.fired {
                        let k = self.counter.max(0) as i64;
                        self.fired = true;
                        self.emit(true, tick_offset_ms(k), out.as_deref_mut());
                        irq_fired = true;
                    }
                    // Real i8253/uPD8253C free-runs past 0: 0 -> 0xFFFF -> 0xFFFE ...
                    self.counter = next.rem_euclid(0x1_0000) as i32;
                } else {
                    self.counter = next as i32;
                }
            }
            PitMode::OneShot => {
                let next = self.counter as i64 - pit_clocks;
                if next <= 0 {
                    if !self.fired {
                        let k = self.counter.max(0) as i64;
                        self.fired = true;
                        self.waiting_trigger = true;
                        self.emit(true, tick_offset_ms(k), out.as_deref_mut());
                        irq_fired = true;
                    }
                    self.counter = next.rem_euclid(0x1_0000) as i32;
                } else {
                    self.counter = next as i32;
                }
            }
            PitMode::SoftwareStrobe | PitMode::HardwareStrobe => {
                let next = self.counter as i64 - pit_clocks;
                if next <= 0 {
                    if !self.fired {
                        let k = self.counter.max(0) as i64;
                        self.fired = true;
                        if self.mode == PitMode::HardwareStrobe {
                            self.waiting_trigger = true;
                        }
                        self.emit(false, tick_offset_ms(k), out.as_deref_mut());
                        if next < 0 {
                            self.emit(true, tick_offset_ms(k + 1), out.as_deref_mut());
                        }
                        irq_fired = true;
                    } else if !self.output {
                        // Complete the 1-clock LOW strobe pulse on the following PIT clock.
                        self.emit(true, tick_offset_ms(0), out.as_deref_mut());
                    }
                    self.counter = next.rem_euclid(0x1_0000) as i32;
                } else {
                    self.counter = next as i32;
                }
            }
            PitMode::RateGenerator => {
                let mut rem = pit_clocks;
                let mut elapsed = 0i64;
                // Fast path when no transition vector is needed and reload == pending_reload
                // over a very long span.
                if out.is_none() && self.reload == self.pending_reload {
                    let r = self.reload.max(1) as i64;
                    let after = self.counter as i64 - rem;
                    if after <= 0 {
                        irq_fired = true;
                        let wraps = (-after) / r + 1;
                        self.counter = (after + wraps * r) as i32;
                        self.output = self.counter != 1;
                    } else {
                        self.counter = after as i32;
                        self.output = self.counter != 1;
                    }
                } else {
                    while rem > 0 {
                        // In Mode 2, OUT goes LOW for 1 PIT clock when counter reaches 1,
                        // then goes HIGH and reloads from `pending_reload` on the next clock.
                        if self.counter > 1 {
                            let to_low = (self.counter - 1) as i64;
                            if rem >= to_low {
                                rem -= to_low;
                                elapsed += to_low;
                                self.counter = 1;
                                self.emit(false, tick_offset_ms(elapsed), out.as_deref_mut());
                            } else {
                                self.counter -= rem as i32;
                                rem = 0;
                            }
                        } else {
                            // `counter <= 1`: next 1 PIT clock finishes the period and reloads.
                            rem -= 1;
                            elapsed += 1;
                            self.reload = self.pending_reload.max(1);
                            self.counter = self.reload;
                            self.emit(true, tick_offset_ms(elapsed), out.as_deref_mut());
                            irq_fired = true;
                        }
                    }
                }
            }
            PitMode::SquareWave => {
                let mut rem = pit_clocks;
                let mut elapsed = 0i64;
                if out.is_none() && self.reload == self.pending_reload {
                    let period = (self.half_high + self.half_low).max(2) as i64;
                    if rem >= self.counter as i64 {
                        // Advance through first half boundary, then fold full periods.
                        rem -= self.counter as i64;
                        if self.output {
                            self.output = false;
                            self.counter = self.half_low.max(1);
                        } else {
                            self.output = true;
                            self.counter = self.half_high.max(1);
                            irq_fired = true;
                        }
                        if rem >= period {
                            let full_periods = rem / period;
                            if full_periods > 0 {
                                irq_fired = true;
                            }
                            rem %= period;
                        }
                        while rem > 0 {
                            if rem >= self.counter as i64 {
                                rem -= self.counter as i64;
                                if self.output {
                                    self.output = false;
                                    self.counter = self.half_low.max(1);
                                } else {
                                    self.output = true;
                                    self.counter = self.half_high.max(1);
                                    irq_fired = true;
                                }
                            } else {
                                self.counter -= rem as i32;
                                rem = 0;
                            }
                        }
                    } else {
                        self.counter -= rem as i32;
                    }
                } else {
                    while rem > 0 {
                        let step = self.counter.max(1) as i64;
                        if rem >= step {
                            rem -= step;
                            elapsed += step;
                            // Apply deferred reload at every half-period boundary (Intel 8253 Mode 3).
                            self.reload = self.pending_reload.max(1);
                            let (hi, lo) = Self::calc_halves(self.reload);
                            self.half_high = hi;
                            self.half_low = lo;
                            if self.output {
                                self.counter = lo;
                                self.emit(false, tick_offset_ms(elapsed), out.as_deref_mut());
                            } else {
                                self.counter = hi;
                                self.emit(true, tick_offset_ms(elapsed), out.as_deref_mut());
                                irq_fired = true;
                            }
                        } else {
                            self.counter -= rem as i32;
                            rem = 0;
                        }
                    }
                }
            }
        }

        irq_fired
    }

    /// Non-destructive live counter read after `extra_pit_clocks` have elapsed since last sync.
    fn current_count_with_extra(&self, extra_pit_clocks: i64) -> u16 {
        let mut clone = self.clone();
        if extra_pit_clocks > 0 {
            let _ = clone.advance(extra_pit_clocks, 0.0, 0.0, None);
        }
        clone.current_count_now()
    }

    fn current_count_now(&self) -> u16 {
        match self.mode {
            PitMode::SquareWave => {
                if self.waiting_initial_load {
                    return 0;
                }
                let rem = self.counter.max(0);
                let cur_half = if self.output {
                    self.half_high
                } else {
                    self.half_low
                };
                if rem >= cur_half {
                    ((self.reload & !1) & 0xFFFF) as u16
                } else {
                    ((rem * 2) & 0xFFFF) as u16
                }
            }
            PitMode::OneShot | PitMode::HardwareStrobe => {
                if self.waiting_initial_load {
                    return 0;
                }
                if self.waiting_trigger {
                    return (self.pending_reload & 0xFFFF) as u16;
                }
                (self.counter & 0xFFFF) as u16
            }
            PitMode::InterruptOnTerminalCount
            | PitMode::RateGenerator
            | PitMode::SoftwareStrobe => (self.counter & 0xFFFF) as u16,
        }
    }

    /// Returns PIT clocks remaining until this channel's next IRQ0 event (if any).
    fn pit_clocks_until_next_irq(&self) -> Option<i64> {
        if !self.active || (!self.gate && self.is_gated_mode()) {
            return None;
        }
        match self.mode {
            PitMode::InterruptOnTerminalCount | PitMode::SoftwareStrobe => {
                if self.fired {
                    None
                } else {
                    Some((self.counter.max(1)) as i64)
                }
            }
            PitMode::OneShot | PitMode::HardwareStrobe => {
                if self.fired || self.waiting_trigger {
                    None
                } else {
                    Some((self.counter.max(1)) as i64)
                }
            }
            PitMode::RateGenerator => Some((self.counter.max(1)) as i64),
            PitMode::SquareWave => {
                if self.output {
                    // Remaining HIGH ticks + next LOW half-period (using pending_reload which
                    // will be loaded at the HIGH->LOW boundary).
                    let next_low = (self.pending_reload / 2).max(1);
                    Some((self.counter.max(1) + next_low) as i64)
                } else {
                    // Remaining LOW ticks until LOW->HIGH rising edge.
                    Some((self.counter.max(1)) as i64)
                }
            }
        }
    }
}

impl Default for PitChannel {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_pit() -> Pit8253 {
        let mut pit = Pit8253::new();
        pit.cpu_freq = PIT_PC98_FREQUENCY_10MHZ as u64; // 1 CPU cycle == 1 PIT clock
        pit.last_cpu_cycles = 0;
        pit
    }

    fn channel_port(channel: u16) -> u16 {
        0x71 + (channel & 3) * 2
    }

    fn setup_channel(pit: &mut Pit8253, channel: u16, mode: u8, reload: u16) {
        let sel = ((channel as u8) & 3) << 6;
        let rl = 3u8 << 4;
        let m = (mode & 7) << 1;
        let port = channel_port(channel);
        let _ = pit.write(0x77, sel | rl | m, 0);
        let _ = pit.write(port, (reload & 0xFF) as u8, 0);
        let _ = pit.write(port, (reload >> 8) as u8, 0);
    }

    #[test]
    fn test_mode2_channel_zero_crossing_count() {
        let mut pit = make_pit();
        setup_channel(&mut pit, 0, 2, 10);
        let _ = pit.set_gate(0, true, 0);

        let resp = pit.tick(100);
        assert!(resp.i8259_irq.is_some(), "IRQ should fire on channel 0");
    }

    #[test]
    fn test_mode2_deferred_reload_on_ch0() {
        let mut pit = make_pit();
        setup_channel(&mut pit, 0, 2, 100);

        // Advance 40 clocks: remaining = 60
        let r1 = pit.tick(40);
        assert!(r1.i8259_irq.is_none());
        assert_eq!(pit.channels[0].counter, 60);

        // Write new reload = 20 while active: must NOT overwrite current counter (60)
        let _ = pit.write(0x71, 20, 40);
        let _ = pit.write(0x71, 0, 40);
        assert_eq!(pit.channels[0].counter, 60);
        assert_eq!(pit.channels[0].reload, 100);
        assert_eq!(pit.channels[0].pending_reload, 20);

        // Still no IRQ at t=99 (remaining=1)
        let r2 = pit.tick(99);
        assert!(r2.i8259_irq.is_none());

        // Period boundary at t=100: fires IRQ0 and loads pending_reload=20
        let r3 = pit.tick(100);
        assert_eq!(r3.i8259_irq, Some(0));
        assert_eq!(pit.channels[0].reload, 20);
        assert_eq!(pit.channels[0].counter, 20);

        // Next IRQ fires 20 clocks later (at t=120)
        assert_eq!(pit.next_irq0_cycle(100), Some(120));
        let r4 = pit.tick(120);
        assert_eq!(r4.i8259_irq, Some(0));
    }

    #[test]
    fn test_mode3_deferred_reload_and_exact_next_irq0_cycle() {
        let mut timing = Timing::new();
        timing.set_freq(10_000_000);
        let mut pit = Pit8253::new();
        pit.init(&mut timing);

        // ch0 Mode 3, reload = 24576 -> exactly 100 Hz @ 2.4576MHz -> 100,000 CPU cycles @ 10MHz
        let _ = pit.write(0x77, 0x36, 0);
        let _ = pit.write(0x71, (24576 & 0xFF) as u8, 0);
        let _ = pit.write(0x71, (24576 >> 8) as u8, 0);

        let target = pit.next_irq0_cycle(0).expect("must schedule ch0");
        assert_eq!(target, 100_000);

        // 1 cycle before target -> no IRQ0
        let before = pit.tick(target - 1);
        assert!(before.i8259_irq.is_none());

        // Exact target cycle -> IRQ0 fires with zero jitter!
        let at = pit.tick(target);
        assert_eq!(at.i8259_irq, Some(0));

        // Write new reload = 2458 while HIGH half-period is running -> deferred to half boundary
        let _ = pit.write(0x71, (2458 & 0xFF) as u8, target + 1000);
        let _ = pit.write(0x71, (2458 >> 8) as u8, target + 1000);
        assert_eq!(pit.channels[0].reload, 24576);
        assert_eq!(pit.channels[0].pending_reload, 2458);
    }

    #[test]
    fn test_mode0_channel_zero_crossing_once() {
        let mut pit = make_pit();
        setup_channel(&mut pit, 0, 0, 5);
        let _ = pit.set_gate(0, true, 0);

        let resp = pit.tick(10);
        assert!(resp.i8259_irq.is_some());
        assert_eq!(pit.next_irq0_cycle(10), None);

        let resp2 = pit.tick(20);
        assert!(resp2.i8259_irq.is_none());

        let resp3 = pit.tick(70_000);
        assert!(resp3.i8259_irq.is_none());
    }

    #[test]
    fn test_mode0_counter_wraps_and_freeruns_after_terminal_count() {
        let mut pit = make_pit();
        setup_channel(&mut pit, 0, 0, 5);
        let _ = pit.set_gate(0, true, 0);

        let r0 = pit.tick(5);
        assert_eq!(r0.i8259_irq, Some(0));
        assert!(pit.channels[0].output);
        let _ = pit.write(0x77, 0x00, 5);
        let lo0 = pit.read(0x71, 5);
        let hi0 = pit.read(0x71, 5);
        assert_eq!(u16::from_le_bytes([lo0, hi0]), 0x0000);

        let r1 = pit.tick(6);
        assert!(r1.i8259_irq.is_none());
        let _ = pit.write(0x77, 0x00, 6);
        let lo1 = pit.read(0x71, 6);
        let hi1 = pit.read(0x71, 6);
        assert_eq!(u16::from_le_bytes([lo1, hi1]), 0xFFFF);

        let r2 = pit.tick(105);
        assert!(r2.i8259_irq.is_none());
        let _ = pit.write(0x77, 0x00, 105);
        let lo2 = pit.read(0x71, 105);
        let hi2 = pit.read(0x71, 105);
        assert_eq!(u16::from_le_bytes([lo2, hi2]), 0xFF9C);

        let b1 = pit.read(0x71, 120);
        let b2 = pit.read(0x71, 137);
        assert!(b1 != 0 || b2 != 0);

        let _ = pit.write(0x71, 10, 140);
        let _ = pit.write(0x71, 0, 140);
        assert!(!pit.channels[0].output);
        let r3 = pit.tick(149);
        assert!(r3.i8259_irq.is_none());
        let r4 = pit.tick(150);
        assert_eq!(r4.i8259_irq, Some(0));
        assert!(pit.channels[0].output);
    }

    #[test]
    fn test_mode4_counter_freeruns_without_refiring_irq0() {
        let mut pit = make_pit();
        setup_channel(&mut pit, 0, 4, 8);
        let _ = pit.set_gate(0, true, 0);

        let r1 = pit.tick(10);
        assert_eq!(r1.i8259_irq, Some(0));
        assert_eq!(pit.channels[0].counter, 0xFFFE);

        let r2 = pit.tick(70_000);
        assert!(r2.i8259_irq.is_none());
    }

    #[test]
    fn test_mode1_one_shot_gate_trigger() {
        let mut pit = make_pit();
        setup_channel(&mut pit, 2, 1, 10);
        let _ = pit.set_gate(2, false, 0);

        assert!(pit.channels[2].output);
        assert!(pit.channels[2].waiting_trigger);

        let _ = pit.set_gate(2, true, 0);
        let _ = pit.tick(5);
        assert!(!pit.channels[2].output);

        let _ = pit.tick(15);
        assert!(pit.channels[2].output);
    }

    #[test]
    fn test_mode1_one_shot_fires_irq0_on_channel0() {
        let mut pit = make_pit();
        setup_channel(&mut pit, 0, 1, 10);
        let _ = pit.set_gate(0, false, 0);
        let _ = pit.set_gate(0, true, 0);

        let r1 = pit.tick(9);
        assert!(r1.i8259_irq.is_none());
        assert!(!pit.channels[0].output);

        let r2 = pit.tick(10);
        assert_eq!(r2.i8259_irq, Some(0));
        assert!(pit.channels[0].output);
    }

    #[test]
    fn test_mode5_hardware_strobe_gate_trigger() {
        let mut pit = make_pit();
        setup_channel(&mut pit, 2, 5, 10);
        let _ = pit.set_gate(2, false, 0);
        let _ = pit.set_gate(2, true, 0);

        let resp = pit.tick(5);
        assert!(pit.channels[2].output);
        assert!(resp.i8259_irq.is_none());

        // Exact terminal count: 1-clock LOW strobe pulse
        let resp_tc = pit.tick(10);
        assert!(!pit.channels[2].output);
        assert!(resp_tc.i8259_irq.is_none());

        // After strobe clock passes: OUT returns HIGH
        let resp2 = pit.tick(15);
        assert!(pit.channels[2].output);
        assert!(resp2.i8259_irq.is_none());
    }

    #[test]
    fn mode3_shorter_reload_does_not_skip_low_half_period() {
        let mut pit = make_pit();
        setup_channel(&mut pit, 1, 3, 2000); // half_high = 1000, half_low = 1000

        let _ = pit.tick(200);
        // Deferred reload = 200 (half_low = 100)
        let _ = pit.write(0x73, 200, 200);
        let _ = pit.write(0x73, 0, 200);

        let r1 = pit.tick(1050); // +850 ticks: crosses HIGH->LOW at +800, 50 ticks into new LOW(100)
        assert_eq!(r1.transitions.len(), 1);
        assert!(!r1.transitions[0].state);
        assert!(!pit.channels[1].output);

        let r2 = pit.tick(1110); // +60 ticks: crosses LOW->HIGH at +50
        assert_eq!(r2.transitions.len(), 1);
        assert!(r2.transitions[0].state);
    }

    #[test]
    fn mode3_current_count_and_unlatched_read() {
        let mut pit = make_pit();
        setup_channel(&mut pit, 1, 3, 1000);

        assert_eq!(pit.channels[1].current_count_now(), 1000);

        let lo = pit.read(0x73, 100);
        let hi = pit.read(0x73, 100);
        assert_eq!(u16::from_le_bytes([lo, hi]), 800);

        let _ = pit.write(0x73, 200, 100);
        let _ = pit.write(0x73, 0, 100);
        let _ = pit.write(0x77, 0x40, 100); // latch ch1
        let lo_l = pit.read(0x73, 200);
        let hi_l = pit.read(0x73, 200);
        assert_eq!(u16::from_le_bytes([lo_l, hi_l]), 800);
    }

    #[test]
    fn pc98_pit_8mhz_base_clock_1996800hz() {
        let mut timing = Timing::new();
        timing.set_freq(8_000_000);
        let mut pit = Pit8253::new();
        pit.set_base_freq_8mhz(true);
        pit.init(&mut timing);

        assert!((pit.base_freq() - PIT_PC98_FREQUENCY_8MHZ).abs() < 1e-6);
        // ch0 Mode 2, reload = 19968 -> 100 Hz @ 1.9968 MHz -> 80,000 CPU cycles @ 8 MHz
        let _ = pit.write(0x77, 0x34, 0);
        let _ = pit.write(0x71, (19968 & 0xFF) as u8, 0);
        let _ = pit.write(0x71, (19968 >> 8) as u8, 0);
        assert_eq!(pit.next_irq0_cycle(0), Some(80_000));
    }

    #[test]
    fn pc98_pit_ch1_beep_24576khz_transitions() {
        let mut timing = Timing::new();
        timing.set_freq(10_000_000);
        let mut pit = Pit8253::new();
        pit.init(&mut timing);

        let resp = pit.tick(100_000);
        assert!(
            resp.transitions.len() >= 36 && resp.transitions.len() <= 44,
            "expected ~40 transitions at ~2000Hz in 10ms, got {}",
            resp.transitions.len()
        );

        let _ = pit.write(0x77, 0x76, 100_000);
        let _ = pit.write(0x73, (2458 & 0xFF) as u8, 100_000);
        let _ = pit.write(0x73, (2458 >> 8) as u8, 100_000);

        let resp2 = pit.tick(200_000);
        assert!(
            resp2.transitions.len() >= 18 && resp2.transitions.len() <= 22,
            "expected ~20 transitions at ~1000Hz in 10ms, got {}",
            resp2.transitions.len()
        );
    }

    #[test]
    fn test_pc98_ch0_write_does_not_desync_ch1_beep_transitions() {
        let mut timing = Timing::new();
        timing.set_freq(10_000_000);
        let mut pit = Pit8253::new();
        pit.init(&mut timing);

        let _ = pit.write(0x77, 0x50, 0); // ch1 Mode 0, LSB-only
        let r1 = pit.write(0x73, 100, 1000);
        assert!(r1.transitions.is_empty() || !r1.transitions.last().unwrap().state);

        let r2 = pit.write(0x71, 0xFF, 1600);
        assert_eq!(r2.transitions.len(), 1);
        assert!(r2.transitions[0].state);
        assert!(
            (r2.transitions[0].offset_ms - (100.0 / 2457.6)).abs() < 0.002,
            "unexpected transition offset: {:?}",
            r2.transitions[0]
        );
        assert_eq!(pit.last_cpu_cycles, 1600);
    }
}
