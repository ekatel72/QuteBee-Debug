// SPDX-License-Identifier: GPL-2.0-or-later

use crate::machine::Timing;
use crate::types::{PC98_CLOCK_MAX_MHZ, PC98_CLOCK_MIN_MHZ, PC98_DEFAULT_SPEED};

/// Clamps `clock_mhz` into the fixed safe emulator range `[PC98_CLOCK_MIN_MHZ, PC98_CLOCK_MAX_MHZ]`.
pub fn clamp_clock_mhz(clock_mhz: f64) -> f64 {
    let base = if clock_mhz.is_finite() {
        clock_mhz
    } else {
        PC98_DEFAULT_SPEED
    };
    base.clamp(PC98_CLOCK_MIN_MHZ, PC98_CLOCK_MAX_MHZ)
}

pub struct SpeedControl {
    max_cycles_per_sec: u64,
    clock_mhz: f64,
}

impl Default for SpeedControl {
    fn default() -> Self {
        Self::new()
    }
}

impl SpeedControl {
    pub fn new() -> SpeedControl {
        SpeedControl {
            max_cycles_per_sec: (PC98_DEFAULT_SPEED * 1_000_000.0) as u64,
            clock_mhz: PC98_DEFAULT_SPEED,
        }
    }

    /// Clamps `speed` (in MHz) into `[PC98_CLOCK_MIN_MHZ, PC98_CLOCK_MAX_MHZ]`,
    /// updates `Timing::set_freq()`, and returns the effective clock in MHz.
    pub fn set_speed(&mut self, speed: f64, timing: &mut Timing) -> f64 {
        let clamped = clamp_clock_mhz(speed);
        if (clamped - speed).abs() > 1e-6 || !speed.is_finite() {
            log::warn!(
                "[MACHINE] Clamped CPU clock {:.2} MHz to fixed bounds [{:.1}, {:.1}] -> {:.2} MHz",
                speed,
                PC98_CLOCK_MIN_MHZ,
                PC98_CLOCK_MAX_MHZ,
                clamped
            );
        }
        self.clock_mhz = clamped;
        self.max_cycles_per_sec = (clamped * 1_000_000.0).round() as u64;
        timing.set_freq(self.max_cycles_per_sec);
        log::info!(
            "[MACHINE] CPU clock set to {:.2} MHz ({} cycles/sec)",
            self.clock_mhz,
            self.max_cycles_per_sec
        );
        self.clock_mhz
    }

    pub fn max_cycles_per_sec(&self) -> u64 {
        self.max_cycles_per_sec
    }

    pub fn clock_mhz(&self) -> f64 {
        self.clock_mhz
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_enforces_fixed_clock_bounds_and_non_finite() {
        assert_eq!(clamp_clock_mhz(2.0), PC98_CLOCK_MIN_MHZ);
        assert_eq!(clamp_clock_mhz(250.0), PC98_CLOCK_MAX_MHZ);
        assert_eq!(clamp_clock_mhz(40.0), 40.0);
        assert_eq!(clamp_clock_mhz(f64::NAN), PC98_DEFAULT_SPEED);
        assert_eq!(clamp_clock_mhz(f64::INFINITY), PC98_DEFAULT_SPEED);
    }

    #[test]
    fn set_speed_clamps_and_updates_timing() {
        let mut sc = SpeedControl::new();
        let mut timing = Timing::new();

        assert_eq!(sc.set_speed(150.0, &mut timing), 100.0);
        assert_eq!(sc.clock_mhz(), 100.0);
        assert_eq!(sc.max_cycles_per_sec(), 100_000_000);
        assert_eq!(timing.freq(), 100_000_000);

        assert_eq!(sc.set_speed(1.0, &mut timing), 5.0);
        assert_eq!(sc.clock_mhz(), 5.0);
        assert_eq!(timing.freq(), 5_000_000);
    }
}
