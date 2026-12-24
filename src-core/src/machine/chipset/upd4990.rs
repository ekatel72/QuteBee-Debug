// SPDX-License-Identifier: GPL-2.0-or-later
//
// NEC uPD4990A RTC emulation for PC-9801.
// Behavior referenced from NP2 (`io/upd4990.c`, `calendar.c`).
// Supports HostLocal and cycle-driven Deterministic clock sources plus Time Set offset.

use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime, Timelike};
use serde::{Deserialize, Serialize};

const UPD4990_REGLEN: usize = 8;

/// Calendar date/time used as the base epoch for deterministic RTC emulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RtcDateTime {
    pub year: i32,   // Full year (e.g. 1992)
    pub month: u32,  // 1..=12
    pub day: u32,    // 1..=31
    pub hour: u32,   // 0..=23
    pub minute: u32, // 0..=59
    pub second: u32, // 0..=59
}

impl RtcDateTime {
    /// Returns `true` if this date/time is a valid Gregorian calendar timestamp in `1..=9999`.
    pub fn is_valid(self) -> bool {
        (1..=9999).contains(&self.year)
            && NaiveDate::from_ymd_opt(self.year, self.month, self.day)
                .and_then(|d| d.and_hms_opt(self.hour, self.minute, self.second))
                .is_some()
    }

    pub fn to_naive(self) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(self.year, self.month.clamp(1, 12), self.day.clamp(1, 31))
            .and_then(|d| {
                d.and_hms_opt(self.hour.min(23), self.minute.min(59), self.second.min(59))
            })
            .unwrap_or_else(|| {
                NaiveDate::from_ymd_opt(1992, 1, 1)
                    .unwrap()
                    .and_hms_opt(0, 0, 0)
                    .unwrap()
            })
    }
}

impl Default for RtcDateTime {
    fn default() -> Self {
        Self {
            year: 1992,
            month: 1,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
        }
    }
}

/// Clock source policy for the NEC uPD4990A RTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum RtcClockSource {
    /// Tracks host wall clock (+ any offset written by guest `Time Set` commands).
    #[default]
    HostLocal,
    /// Fully deterministic clock starting at `base` and advancing solely from emulated CPU time.
    Deterministic { base: RtcDateTime },
}

#[derive(Debug, Clone)]
pub struct Upd4990 {
    last: u8,
    serial: u8,
    parallel: u8,
    reg: [u8; UPD4990_REGLEN],
    pos: usize,
    cdat: u8,
    regsft: bool,
    clock_source: RtcClockSource,
    /// Guest `Time Set` adjustment in whole seconds relative to base clock source.
    offset_secs: i64,
    /// Accumulated emulated seconds (used in `Deterministic` mode).
    virtual_elapsed_secs: f64,
    last_cpu_cycles: u64,
}

impl Upd4990 {
    pub const PC98_PORT: u16 = 0x20;

    pub fn new() -> Self {
        Self {
            last: 0,
            serial: 0,
            parallel: 0,
            reg: [0; UPD4990_REGLEN],
            pos: 0,
            cdat: 0,
            regsft: false,
            clock_source: RtcClockSource::HostLocal,
            offset_secs: 0,
            virtual_elapsed_secs: 0.0,
            last_cpu_cycles: 0,
        }
    }

    pub fn set_clock_source(&mut self, source: RtcClockSource) {
        self.clock_source = source;
        self.offset_secs = 0;
        self.virtual_elapsed_secs = 0.0;
    }

    #[allow(dead_code)]
    #[inline]
    pub fn clock_source(&self) -> RtcClockSource {
        self.clock_source
    }

    #[allow(dead_code)]
    #[inline]
    pub fn offset_secs(&self) -> i64 {
        self.offset_secs
    }

    pub fn reset(&mut self) {
        let source = self.clock_source;
        *self = Self::new();
        self.clock_source = source;
    }

    /// Accumulates elapsed virtual seconds up to `cpu_cycles` at `cpu_freq` Hz.
    pub fn advance_time(&mut self, cpu_cycles: u64, cpu_freq: u64) {
        let elapsed = cpu_cycles.saturating_sub(self.last_cpu_cycles);
        self.last_cpu_cycles = cpu_cycles;
        if elapsed > 0 && cpu_freq > 0 {
            self.virtual_elapsed_secs += elapsed as f64 / cpu_freq as f64;
        }
    }

    pub fn reset_cpu_cycles(&mut self, cpu_cycles: u64) {
        self.last_cpu_cycles = cpu_cycles;
    }

    pub fn cdat(&self) -> u8 {
        self.cdat & 0x01
    }

    pub fn write_port(&mut self, value: u8, cpu_cycles: u64, cpu_freq: u64) {
        self.advance_time(cpu_cycles, cpu_freq);

        let changed = value ^ self.last;
        self.last = value;

        if (value & 0x08) != 0 {
            if (changed & 0x08) != 0 {
                let mut cmd = self.parallel;
                if cmd == 7 {
                    cmd = self.serial & 0x0F;
                }
                self.execute_command(cmd);
            }
        } else if (value & 0x10) != 0 {
            if (changed & 0x10) != 0 {
                if self.parallel == 7 {
                    self.serial >>= 1;
                }
                if self.regsft && self.pos > 0 {
                    self.pos -= 1;
                }
                let byte_idx = self.pos / 8;
                let bit_shift = (!self.pos) & 7;
                self.cdat = (self.reg[byte_idx] >> bit_shift) & 1;
            }
        } else {
            self.parallel = value & 0x07;
            if self.parallel == 7 {
                self.serial &= 0x0F;
                self.serial |= (value >> 1) & 0x10;
            }
            let byte_idx = self.pos / 8;
            let mask = 0x80u8 >> (self.pos & 7);
            if (value & 0x20) != 0 {
                self.reg[byte_idx] |= mask;
            } else {
                self.reg[byte_idx] &= !mask;
            }
        }
    }

    pub fn current_datetime(&self) -> NaiveDateTime {
        self.base_datetime_without_offset() + Duration::seconds(self.offset_secs)
    }

    fn execute_command(&mut self, cmd: u8) {
        match cmd {
            // 0x00: Register Hold
            0x00 => {
                self.regsft = false;
            }
            // 0x01: Register Shift
            0x01 => {
                self.regsft = true;
                self.pos = (UPD4990_REGLEN * 8) - 1;
                self.cdat = self.reg[UPD4990_REGLEN - 1] & 1;
            }
            // 0x02: Time Set / Counter Hold — latch shift register into offset_secs
            0x02 => {
                self.regsft = false;
                let bcd = &self.reg[UPD4990_REGLEN - 6..UPD4990_REGLEN];
                if let Some(target_dt) = Self::decode_bcd_datetime(bcd) {
                    let base_dt = self.base_datetime_without_offset();
                    self.offset_secs = (target_dt - base_dt).num_seconds();
                }
            }
            // 0x03: Time Read
            0x03 => {
                self.regsft = false;
                self.reg = [0; UPD4990_REGLEN];
                let bcd = self.current_time_bcd();
                self.reg[UPD4990_REGLEN - 6..UPD4990_REGLEN].copy_from_slice(&bcd);
                self.cdat = self.reg[UPD4990_REGLEN - 1] & 1;
                // NP2 Compatible: Identification Byte for uPD4990A
                self.reg[UPD4990_REGLEN - 7] = 0x01;
            }
            _ => {}
        }
    }

    fn base_datetime_without_offset(&self) -> NaiveDateTime {
        match self.clock_source {
            RtcClockSource::HostLocal => Local::now().naive_local(),
            RtcClockSource::Deterministic { base } => {
                let secs = self.virtual_elapsed_secs.floor() as i64;
                base.to_naive() + Duration::seconds(secs)
            }
        }
    }

    fn current_time_bcd(&self) -> [u8; 6] {
        let now = self.current_datetime();
        let year = now.year().rem_euclid(100) as u32;
        let month = now.month(); // 1..=12
        let weekday = now.weekday().num_days_from_sunday(); // 0=Sun..6=Sat
        let day = now.day();
        let hour = now.hour();
        let minute = now.minute();
        let second = now.second();
        [
            Self::to_bcd(year),
            (((month & 0x0F) << 4) | (weekday & 0x0F)) as u8,
            Self::to_bcd(day),
            Self::to_bcd(hour),
            Self::to_bcd(minute),
            Self::to_bcd(second),
        ]
    }

    fn decode_bcd_datetime(bcd: &[u8]) -> Option<NaiveDateTime> {
        if bcd.len() < 6 {
            return None;
        }
        let yy = Self::from_bcd(bcd[0])? as i32;
        let full_year = if yy >= 80 { 1900 + yy } else { 2000 + yy };
        let month = ((bcd[1] >> 4) & 0x0F) as u32;
        let day = Self::from_bcd(bcd[2])?;
        let hour = Self::from_bcd(bcd[3])?;
        let minute = Self::from_bcd(bcd[4])?;
        let second = Self::from_bcd(bcd[5])?;
        NaiveDate::from_ymd_opt(full_year, month, day)?.and_hms_opt(hour, minute, second)
    }

    #[inline]
    fn to_bcd(v: u32) -> u8 {
        ((((v / 10) % 10) << 4) | (v % 10)) as u8
    }

    #[inline]
    fn from_bcd(b: u8) -> Option<u32> {
        let hi = (b >> 4) as u32;
        let lo = (b & 0x0F) as u32;
        if hi <= 9 && lo <= 9 {
            Some(hi * 10 + lo)
        } else {
            None
        }
    }
}

impl Default for Upd4990 {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_48bits(rtc: &mut Upd4990, cpu_cycles: u64, cpu_freq: u64) -> [u8; 6] {
        // Command 0x03 (Time Read): DATA=0x03 -> STB=1 (0x0B) -> STB=0 (0x03)
        rtc.write_port(0x03, cpu_cycles, cpu_freq);
        rtc.write_port(0x0B, cpu_cycles, cpu_freq);
        rtc.write_port(0x03, cpu_cycles, cpu_freq);

        // Command 0x01 (Register Shift)
        rtc.write_port(0x01, cpu_cycles, cpu_freq);
        rtc.write_port(0x09, cpu_cycles, cpu_freq);
        rtc.write_port(0x01, cpu_cycles, cpu_freq);

        let mut bytes = [0u8; 6];
        for byte_idx in (0..6).rev() {
            let mut b = 0u8;
            for bit in 0..8 {
                b |= rtc.cdat() << bit;
                rtc.write_port(0x11, cpu_cycles, cpu_freq); // CLK=1
                rtc.write_port(0x01, cpu_cycles, cpu_freq); // CLK=0
            }
            bytes[byte_idx] = b;
        }
        bytes
    }

    fn shift_in_and_time_set(rtc: &mut Upd4990, bytes: [u8; 6], cpu_cycles: u64, cpu_freq: u64) {
        // Command 0x01 (Register Shift): sets pos = 63
        rtc.write_port(0x01, cpu_cycles, cpu_freq);
        rtc.write_port(0x09, cpu_cycles, cpu_freq);
        rtc.write_port(0x01, cpu_cycles, cpu_freq);

        // Shift in 48 bits from byte 5 bit 0 (LSB of seconds) up to byte 0 bit 7 (MSB of year)
        for byte_idx in (0..6).rev() {
            let b = bytes[byte_idx];
            for bit in 0..8 {
                let d_bit = if ((b >> bit) & 1) != 0 { 0x20 } else { 0x00 };
                rtc.write_port(0x01 | d_bit, cpu_cycles, cpu_freq); // set DATA bit at current pos
                rtc.write_port(0x11 | d_bit, cpu_cycles, cpu_freq); // CLK=1 -> advance pos
                rtc.write_port(0x01, cpu_cycles, cpu_freq); // CLK=0
            }
        }

        // Command 0x02 (Time Set): STB=1 -> STB=0
        rtc.write_port(0x02, cpu_cycles, cpu_freq);
        rtc.write_port(0x0A, cpu_cycles, cpu_freq);
        rtc.write_port(0x02, cpu_cycles, cpu_freq);
    }

    #[test]
    fn upd4990_time_read_and_shift_out_48bits() {
        let mut rtc = Upd4990::new();
        let bytes = read_48bits(&mut rtc, 0, 10_000_000);
        assert!(bytes[5] <= 0x59, "invalid BCD second: {:#04X}", bytes[5]);
        assert!(bytes[4] <= 0x59, "invalid BCD minute: {:#04X}", bytes[4]);
        assert!(bytes[3] <= 0x23, "invalid BCD hour: {:#04X}", bytes[3]);
        let month = bytes[1] >> 4;
        assert!((1..=12).contains(&month), "invalid month: {month}");
    }

    #[test]
    fn upd4990_deterministic_mode_advances_strictly_by_cpu_cycles() {
        let mut rtc = Upd4990::new();
        // 1992-02-28 23:59:58 (1992 is a leap year -> +3s = 1992-02-29 00:00:01, Saturday=6)
        rtc.set_clock_source(RtcClockSource::Deterministic {
            base: RtcDateTime {
                year: 1992,
                month: 2,
                day: 28,
                hour: 23,
                minute: 59,
                second: 58,
            },
        });
        let freq = 10_000_000u64;

        let b0 = read_48bits(&mut rtc, 0, freq);
        assert_eq!(b0[0], 0x92); // year 92
        assert_eq!(b0[1] >> 4, 2); // Feb
        assert_eq!(b0[2], 0x28); // day 28
        assert_eq!(b0[3], 0x23); // 23h
        assert_eq!(b0[4], 0x59); // 59m
        assert_eq!(b0[5], 0x58); // 58s

        // Advance 3.0 seconds = 30,000,000 cycles @ 10MHz
        let b1 = read_48bits(&mut rtc, 30_000_000, freq);
        assert_eq!(b1[0], 0x92);
        assert_eq!(b1[1], 0x26); // Feb (2) | Saturday (6)
        assert_eq!(b1[2], 0x29); // leap day 29
        assert_eq!(b1[3], 0x00);
        assert_eq!(b1[4], 0x00);
        assert_eq!(b1[5], 0x01);
    }

    #[test]
    fn upd4990_time_set_persists_offset_and_continues_ticking() {
        let mut rtc = Upd4990::new();
        rtc.set_clock_source(RtcClockSource::Deterministic {
            base: RtcDateTime::default(), // 1992-01-01 00:00:00
        });
        let freq = 10_000_000u64;

        // Guest sets 1995-07-15 12:34:50 (Saturday = 6) at cycle 10_000_000 (+1s)
        let target = [0x95, 0x76, 0x15, 0x12, 0x34, 0x50];
        shift_in_and_time_set(&mut rtc, target, 10_000_000, freq);

        // Read back 10 seconds later (cycle 110_000_000): expects 1995-07-15 12:35:00
        let out = read_48bits(&mut rtc, 110_000_000, freq);
        assert_eq!(out[0], 0x95);
        assert_eq!(out[1], 0x76);
        assert_eq!(out[2], 0x15);
        assert_eq!(out[3], 0x12);
        assert_eq!(out[4], 0x35);
        assert_eq!(out[5], 0x00);
    }
}
