// SPDX-License-Identifier: GPL-2.0-or-later
//
// Event-driven cycle scheduler with sub-cycle fractional frequency precision.
// Originally ported from XTulator (`XTulator/timing.c`), refactored for PC-9801 P21.

use crate::types::{Timer, TimerCalleeId, TimerMode, PC98_DEFAULT_FREQUENCY, PC98_VSYNC_HZ};
use std::mem;

/// Safe clamp bounds for video frame pacing rate (Hz).
const MIN_FRAME_RATE_HZ: f64 = 20.0;
const MAX_FRAME_RATE_HZ: f64 = 120.0;

pub struct Timing {
    frequency_hz: u64,
    frame_rate_hz: f64,
    frame_cycle_frac: f64,
    timers: Vec<Timer>,
    cpu_cycles: u64,
    remaining_cpu_cycles: u64,
    next_fire_cycle: u64,
    pending_callees: Vec<TimerCalleeId>,
}

impl Timing {
    pub fn new() -> Timing {
        Timing {
            frequency_hz: PC98_DEFAULT_FREQUENCY,
            frame_rate_hz: PC98_VSYNC_HZ,
            frame_cycle_frac: 0.0,
            timers: Vec::new(),
            cpu_cycles: 0,
            remaining_cpu_cycles: 0,
            next_fire_cycle: u64::MAX,
            pending_callees: Vec::new(),
        }
    }

    pub fn clear_timers(&mut self) {
        self.timers.clear();
        self.pending_callees.clear();
        self.cpu_cycles = 0;
        self.remaining_cpu_cycles = 0;
        self.frame_cycle_frac = 0.0;
        self.next_fire_cycle = u64::MAX;
    }

    /// Sets the nominal frame rate (typically synced with GDC VSYNC rate).
    pub fn set_frame_rate_hz(&mut self, hz: f64) {
        if hz.is_finite() && hz > 0.0 {
            self.frame_rate_hz = hz.clamp(MIN_FRAME_RATE_HZ, MAX_FRAME_RATE_HZ);
        }
    }

    #[inline]
    pub fn frame_rate_hz(&self) -> f64 {
        self.frame_rate_hz
    }

    /// Begins a new frame budget using the current `frame_rate_hz` with sub-cycle carry.
    pub fn reset_cycles(&mut self, cpu_cycles: u64) {
        self.cpu_cycles = cpu_cycles;
        let exact = (self.frequency_hz as f64 / self.frame_rate_hz) + self.frame_cycle_frac;
        let budget = (exact.floor() as u64).max(1);
        self.frame_cycle_frac = exact - budget as f64;
        self.remaining_cpu_cycles = budget;
    }

    /// Begins a frame whose budget is explicitly aligned to `target_cycles` (e.g. next VSYNC edge),
    /// clamped to `[min_frame, max_frame]` so pathological GDC `SYNC` values never stall the host.
    pub fn reset_cycles_with_budget(&mut self, cpu_cycles: u64, target_cycles: u64) {
        self.cpu_cycles = cpu_cycles;
        let min_budget = ((self.frequency_hz as f64 / MAX_FRAME_RATE_HZ).floor() as u64).max(1);
        let max_budget =
            ((self.frequency_hz as f64 / MIN_FRAME_RATE_HZ).ceil() as u64).max(min_budget);
        self.remaining_cpu_cycles = target_cycles.clamp(min_budget, max_budget);
    }

    #[inline]
    pub fn remaining_cycles(&self) -> u64 {
        self.remaining_cpu_cycles
    }

    #[inline]
    pub fn has_ready_event(&self) -> bool {
        !self.pending_callees.is_empty()
    }

    pub fn take_callees(&mut self) -> Vec<TimerCalleeId> {
        mem::take(&mut self.pending_callees)
    }

    #[inline]
    pub fn next_fire_cycle(&self) -> u64 {
        self.next_fire_cycle
    }

    #[inline]
    pub fn cycles(&self) -> u64 {
        self.cpu_cycles
    }

    #[inline]
    pub fn freq(&self) -> u64 {
        self.frequency_hz
    }

    pub fn update(&mut self, cpu_cycles: u64) {
        let prev = self.cpu_cycles;
        self.cpu_cycles = cpu_cycles;
        self.remaining_cpu_cycles = self
            .remaining_cpu_cycles
            .saturating_sub(cpu_cycles.saturating_sub(prev));

        if self.next_fire_cycle <= self.cpu_cycles {
            self.prepare_callees();
            self.recalculate_next_fire_cycle();
        }
    }

    /// Registers an event-driven one-shot timer (initially disabled).
    pub fn add_oneshot_timer(&mut self, callee_id: TimerCalleeId) -> u32 {
        let timer = Timer {
            mode: TimerMode::OneShot,
            interval: 0,
            interval_f64: 0.0,
            frac_cycles: 0.0,
            last_fire: self.cpu_cycles,
            next_fire: u64::MAX,
            enabled: false,
            callee_id,
            hz_f64: 0.0,
        };
        self.timers.push(timer);
        self.timers.len() as u32 - 1
    }

    /// Registers a periodic timer specified by an exact floating-point frequency in Hz.
    pub fn add_periodic_freq_timer(
        &mut self,
        callee_id: TimerCalleeId,
        hz: f64,
        enabled: bool,
    ) -> u32 {
        let valid_hz = if hz.is_finite() && hz > 0.0 { hz } else { 1.0 };
        let interval_f64 = (self.frequency_hz as f64 / valid_hz).max(1.0);
        let step = (interval_f64.floor() as u64).max(1);
        let frac = interval_f64 - step as f64;
        let cur = self.cpu_cycles;
        let timer = Timer {
            mode: TimerMode::Periodic,
            interval: step,
            interval_f64,
            frac_cycles: if enabled { frac } else { 0.0 },
            last_fire: cur,
            next_fire: if enabled {
                cur.saturating_add(step)
            } else {
                u64::MAX
            },
            enabled,
            callee_id,
            hz_f64: valid_hz,
        };
        self.timers.push(timer);
        let id = self.timers.len() as u32 - 1;
        if enabled {
            self.recalculate_next_fire_cycle();
        }
        id
    }

    /// Registers a periodic timer specified directly in CPU cycles.
    pub fn add_periodic_cycle_timer(
        &mut self,
        callee_id: TimerCalleeId,
        interval_cycles: u64,
        enabled: bool,
    ) -> u32 {
        let step = interval_cycles.max(1);
        let cur = self.cpu_cycles;
        let timer = Timer {
            mode: TimerMode::Periodic,
            interval: step,
            interval_f64: step as f64,
            frac_cycles: 0.0,
            last_fire: cur,
            next_fire: if enabled {
                cur.saturating_add(step)
            } else {
                u64::MAX
            },
            enabled,
            callee_id,
            hz_f64: 0.0,
        };
        self.timers.push(timer);
        let id = self.timers.len() as u32 - 1;
        if enabled {
            self.recalculate_next_fire_cycle();
        }
        id
    }

    /// Schedules a one-shot (or next event of any) timer at an exact absolute CPU cycle.
    pub fn schedule_at(&mut self, tnum: u32, target_cycle: u64) {
        if let Some(tmr) = self.timers.get_mut(tnum as usize) {
            tmr.enabled = true;
            tmr.last_fire = self.cpu_cycles;
            tmr.next_fire = target_cycle;
            tmr.frac_cycles = 0.0;
            self.recalculate_next_fire_cycle();
        } else {
            panic!("schedule_at({tnum}) failed");
        }
    }

    /// Schedules a one-shot timer `delay_cycles` after `self.cpu_cycles`.
    pub fn schedule_after(&mut self, tnum: u32, delay_cycles: u64) {
        let target = self.cpu_cycles.saturating_add(delay_cycles.max(1));
        self.schedule_at(tnum, target);
    }

    /// Updates a periodic timer's frequency in Hz (auto-scaled on `set_freq`).
    pub fn update_interval_freq(&mut self, tnum: u32, frequency: f64) {
        if !frequency.is_finite() || frequency <= 0.0 {
            return;
        }
        let freq = self.frequency_hz as f64;
        if let Some(tmr) = self.timers.get_mut(tnum as usize) {
            let interval_f64 = (freq / frequency).max(1.0);
            let step = (interval_f64.floor() as u64).max(1);
            tmr.hz_f64 = frequency;
            tmr.interval_f64 = interval_f64;
            tmr.interval = step;
            tmr.frac_cycles = 0.0;
            if tmr.enabled && tmr.mode == TimerMode::Periodic {
                let candidate = tmr.last_fire.saturating_add(step);
                tmr.next_fire = candidate.max(self.cpu_cycles.saturating_add(1));
            }
            self.recalculate_next_fire_cycle();
        } else {
            panic!("update_interval_freq({tnum}) failed");
        }
    }

    /// Updates a periodic timer's interval directly in CPU cycles.
    pub fn update_interval(&mut self, tnum: u32, interval: u64) {
        let step = interval.max(1);
        if let Some(tmr) = self.timers.get_mut(tnum as usize) {
            tmr.interval = step;
            tmr.interval_f64 = step as f64;
            tmr.hz_f64 = 0.0;
            tmr.frac_cycles = 0.0;
            if tmr.enabled && tmr.mode == TimerMode::Periodic {
                let candidate = tmr.last_fire.saturating_add(step);
                tmr.next_fire = candidate.max(self.cpu_cycles.saturating_add(1));
            }
            self.recalculate_next_fire_cycle();
        } else {
            panic!("update_interval({tnum}) failed");
        }
    }

    pub fn enable_timer(&mut self, tnum: u32) {
        let cur = self.cpu_cycles;
        if let Some(tmr) = self.timers.get_mut(tnum as usize) {
            tmr.enabled = true;
            tmr.last_fire = cur;
            tmr.frac_cycles = 0.0;
            let step_f = tmr.interval_f64.max(1.0);
            let step = (step_f.floor() as u64).max(1);
            tmr.frac_cycles = step_f - step as f64;
            tmr.next_fire = cur.saturating_add(step);
            self.recalculate_next_fire_cycle();
        } else {
            panic!("enable_timer({tnum}) failed");
        }
    }

    pub fn disable_timer(&mut self, tnum: u32) {
        if let Some(tmr) = self.timers.get_mut(tnum as usize) {
            tmr.enabled = false;
            tmr.next_fire = u64::MAX;
            self.recalculate_next_fire_cycle();
        } else {
            panic!("disable_timer({tnum}) failed");
        }
    }

    /// Changes emulated CPU frequency without introducing integer-truncation drift.
    pub fn set_freq(&mut self, freq: u64) {
        let old_freq = self.frequency_hz.max(1);
        let new_freq = freq.max(1);
        if old_freq == new_freq {
            return;
        }
        let ratio = new_freq as f64 / old_freq as f64;
        self.frequency_hz = new_freq;

        let cur = self.cpu_cycles;
        for timer in &mut self.timers {
            if timer.hz_f64 > 0.0 {
                let new_interval_f64 = (new_freq as f64 / timer.hz_f64).max(1.0);
                timer.interval_f64 = new_interval_f64;
                timer.interval = (new_interval_f64.floor() as u64).max(1);
                if timer.enabled && timer.mode == TimerMode::Periodic && timer.next_fire > cur {
                    let old_rem = timer.next_fire - cur;
                    let scaled_rem = ((old_rem as f64) * ratio).round().max(1.0) as u64;
                    timer.next_fire = cur.saturating_add(scaled_rem);
                    timer.last_fire = timer.next_fire.saturating_sub(timer.interval);
                    timer.frac_cycles = 0.0;
                }
            }
        }
        self.recalculate_next_fire_cycle();
    }

    fn recalculate_next_fire_cycle(&mut self) {
        let mut next_fire = u64::MAX;
        for timer in &self.timers {
            if !timer.enabled {
                continue;
            }
            if timer.next_fire < next_fire {
                next_fire = timer.next_fire;
            }
        }
        self.next_fire_cycle = next_fire;
    }

    fn prepare_callees(&mut self) {
        let cur = self.cpu_cycles;
        let mut fired: Vec<(u64, usize, TimerCalleeId)> = Vec::new();

        for (idx, timer) in self.timers.iter_mut().enumerate() {
            if !timer.enabled || cur < timer.next_fire {
                continue;
            }
            match timer.mode {
                TimerMode::OneShot => {
                    let fire_at = timer.next_fire;
                    timer.last_fire = fire_at;
                    timer.enabled = false;
                    timer.next_fire = u64::MAX;
                    fired.push((fire_at, idx, timer.callee_id));
                }
                TimerMode::Periodic => {
                    let base_interval = timer.interval_f64.max(1.0);
                    // Guard against extreme lag jumps (> 100 missed periods).
                    let jump_guard = (base_interval * 100.0) as u64;
                    if jump_guard > 0 && cur.saturating_sub(timer.next_fire) >= jump_guard {
                        timer.next_fire = cur;
                        timer.frac_cycles = 0.0;
                    }
                    while cur >= timer.next_fire {
                        let fire_at = timer.next_fire;
                        fired.push((fire_at, idx, timer.callee_id));
                        timer.last_fire = fire_at;
                        let step_f = base_interval + timer.frac_cycles;
                        let step = (step_f.floor() as u64).max(1);
                        timer.frac_cycles = step_f - step as f64;
                        timer.next_fire = fire_at.saturating_add(step);
                    }
                }
            }
        }

        if fired.len() > 1 {
            fired.sort_unstable_by_key(|&(cyc, idx, _)| (cyc, idx));
        }
        for (_, _, callee) in fired {
            self.pending_callees.push(callee);
        }
    }
}

impl Default for Timing {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oneshot_timer_fires_exact_cycle_and_auto_disables() {
        let mut timing = Timing::new();
        timing.set_freq(10_000_000);
        let id = timing.add_oneshot_timer(TimerCalleeId::I8253);
        timing.schedule_at(id, 12_345);
        assert_eq!(timing.next_fire_cycle(), 12_345);

        timing.update(12_344);
        assert!(!timing.has_ready_event());

        timing.update(12_345);
        assert_eq!(timing.take_callees(), vec![TimerCalleeId::I8253]);
        assert_eq!(timing.next_fire_cycle(), u64::MAX);

        timing.update(50_000);
        assert!(!timing.has_ready_event());
    }

    #[test]
    fn periodic_f64_timer_eliminates_integer_truncation_drift() {
        let mut timing = Timing::new();
        timing.set_freq(10_000_000);
        // 56.42 Hz -> 177,242.1127... cycles/period (integer truncation would lose 0.1127/period)
        let target_hz = 56.42;
        let _id = timing.add_periodic_freq_timer(TimerCalleeId::Pc98Vsync, target_hz, true);

        let mut total_fires = 0u64;
        let total_cycles = 100_000_000u64; // 10 seconds @ 10MHz
        let mut cyc = 0u64;
        while cyc < total_cycles {
            cyc = timing.next_fire_cycle().min(total_cycles);
            timing.update(cyc);
            total_fires += timing.take_callees().len() as u64;
        }
        // Expected: floor(564.2) = 564 fires in 10 seconds (zero drift).
        assert_eq!(total_fires, 564);
    }

    #[test]
    fn set_freq_preserves_fractional_hz_and_scales_remaining() {
        let mut timing = Timing::new();
        timing.set_freq(10_000_000);
        let _id = timing.add_periodic_freq_timer(TimerCalleeId::Pc98Mouse, 120.5, true);
        let first_fire = timing.next_fire_cycle();
        assert!((first_fire as i64 - 82_987).abs() <= 1);

        // Advance halfway, then double CPU clock to 20 MHz.
        timing.update(41_493);
        timing.set_freq(20_000_000);
        let scaled_rem = timing.next_fire_cycle() - 41_493;
        // Remaining ~41,494 cycles @ 10MHz -> ~82,988 cycles @ 20MHz.
        assert!(
            (scaled_rem as i64 - 82_988).abs() <= 2,
            "unexpected scaled_rem={scaled_rem}"
        );
    }

    #[test]
    fn simultaneous_timers_fire_in_chronological_order() {
        let mut timing = Timing::new();
        let id_a = timing.add_oneshot_timer(TimerCalleeId::Pc98SasiInt);
        let id_b = timing.add_oneshot_timer(TimerCalleeId::I8253);
        timing.schedule_at(id_a, 500);
        timing.schedule_at(id_b, 300);

        timing.update(600);
        assert_eq!(
            timing.take_callees(),
            vec![TimerCalleeId::I8253, TimerCalleeId::Pc98SasiInt]
        );
    }
}
