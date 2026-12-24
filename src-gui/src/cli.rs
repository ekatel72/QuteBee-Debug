// SPDX-License-Identifier: GPL-2.0-or-later

use anyhow::{bail, Result};
use qutebee_core::emu_api::RtcDateTime;
use qutebee_debug::HeadlessLoadOptions;
use std::path::PathBuf;

pub const CONFIG_FLAG_SHORT: &str = "-c";
pub const CONFIG_FLAG_LONG: &str = "--config";

const AUTOSTART_FLAG_SHORT: &str = "-a";
const AUTOSTART_FLAG_LONG: &str = "--autostart";
const HELP_FLAG_SHORT: &str = "-h";
const HELP_FLAG_LONG: &str = "--help";

const CONTROL_SOCKET_FLAG: &str = "--control-socket";
const CONTROL_PORT_FLAG: &str = "--control-port";
const CONTROL_TOKEN_FLAG: &str = "--control-token";
const PAUSED_FLAG: &str = "--paused";
const DISK_READONLY_FLAG: &str = "--disk-readonly";
const DETERMINISTIC_RTC_FLAG: &str = "--deterministic-rtc";
const SKIP_SF2_FLAG: &str = "--skip-sf2";
const DISABLE_AUDIO_SYNTH_FLAG: &str = "--disable-audio-synth";
const ARCHIVE_CAPACITY_FLAG: &str = "--archive-capacity";

const USAGE: &str = "\
Usage: qutebee-debug [OPTIONS]
  -c, --config <PATH>                Path to config.toml (no fallback search)
  -a, --autostart                    Skip settings window and start emulation immediately
  --control-socket <PATH>            Listen for local IPC on Unix domain socket (macOS/Linux)
  --control-port <PORT>              Listen for local IPC on 127.0.0.1:<PORT> (0 = ephemeral)
  --control-token <TOKEN>            Shared auth token for IPC (auto-generated for --control-port if omitted)
  --paused                           Start emulation paused at frame 0 waiting for GUI/IPC control
  --disk-readonly                    Force non-destructive FDD/HDD CoW mode (no host disk writes)
  --deterministic-rtc <DATETIME>     Fix RTC epoch (YYYY-MM-DDTHH:MM:SS)
  --skip-sf2                         Skip MIDI SoundFont (.sf2) loading
  --disable-audio-synth              Disable Sound86/MPU-PC98II synthesis
  --archive-capacity <N>             Initial FrameArchive ring capacity (default: 0)
  -h, --help                         Show this help";

/// Local IPC listener endpoint configured via CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlEndpoint {
    UnixSocket(PathBuf),
    TcpPort(u16),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CliOptions {
    pub config_path: Option<PathBuf>,
    pub autostart: bool,
    pub control: Option<ControlEndpoint>,
    pub control_token: Option<String>,
    pub paused: bool,
    pub disk_readonly: bool,
    pub deterministic_rtc: Option<RtcDateTime>,
    pub skip_sf2: bool,
    pub disable_audio_synth: bool,
    pub archive_capacity: usize,
}

impl CliOptions {
    pub fn parse(args: &[String]) -> Result<CliOptions> {
        let mut opts = CliOptions::default();
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            let (flag, inline_val) = if arg.starts_with("--") {
                match arg.split_once('=') {
                    Some((f, v)) => (f, Some(v)),
                    None => (arg.as_str(), None),
                }
            } else {
                (arg.as_str(), None)
            };

            match flag {
                CONFIG_FLAG_SHORT | CONFIG_FLAG_LONG => {
                    let value = take_value(flag, inline_val, &mut iter)?;
                    set_config_path(&mut opts, flag, value)?;
                }
                AUTOSTART_FLAG_SHORT | AUTOSTART_FLAG_LONG => {
                    reject_inline_value(arg, inline_val)?;
                    opts.autostart = true;
                }
                CONTROL_SOCKET_FLAG => {
                    let value = take_value(flag, inline_val, &mut iter)?;
                    set_control_socket(&mut opts, value)?;
                }
                CONTROL_PORT_FLAG => {
                    let value = take_value(flag, inline_val, &mut iter)?;
                    set_control_port(&mut opts, value)?;
                }
                CONTROL_TOKEN_FLAG => {
                    let value = take_value(flag, inline_val, &mut iter)?;
                    set_control_token(&mut opts, value)?;
                }
                PAUSED_FLAG => {
                    reject_inline_value(arg, inline_val)?;
                    opts.paused = true;
                }
                DISK_READONLY_FLAG => {
                    reject_inline_value(arg, inline_val)?;
                    opts.disk_readonly = true;
                }
                DETERMINISTIC_RTC_FLAG => {
                    let value = take_value(flag, inline_val, &mut iter)?;
                    opts.deterministic_rtc = Some(parse_rtc_datetime(value)?);
                }
                SKIP_SF2_FLAG => {
                    reject_inline_value(arg, inline_val)?;
                    opts.skip_sf2 = true;
                }
                DISABLE_AUDIO_SYNTH_FLAG => {
                    reject_inline_value(arg, inline_val)?;
                    opts.disable_audio_synth = true;
                }
                ARCHIVE_CAPACITY_FLAG => {
                    let value = take_value(flag, inline_val, &mut iter)?;
                    opts.archive_capacity = parse_archive_capacity(value)?;
                }
                _ => bail!("Unknown argument: {}\n{}", arg, USAGE),
            }
        }
        // Enabling IPC remote control implies skipping the launcher UI.
        if opts.control.is_some() {
            opts.autostart = true;
        }
        Ok(opts)
    }

    pub fn wants_help(args: &[String]) -> bool {
        args.iter()
            .any(|a| a == HELP_FLAG_SHORT || a == HELP_FLAG_LONG)
    }

    pub fn usage() -> &'static str {
        USAGE
    }

    /// Converts CLI override flags into `HeadlessLoadOptions` for `materialize_machine_config`.
    pub fn to_load_options(&self) -> HeadlessLoadOptions {
        HeadlessLoadOptions {
            deterministic_rtc: self.deterministic_rtc,
            disk_readonly: self.disk_readonly,
            fdd_force_write_protect: false,
            skip_sf2: self.skip_sf2,
            disable_audio_synth: self.disable_audio_synth,
        }
    }
}

fn take_value<'a>(
    flag: &str,
    inline_val: Option<&'a str>,
    iter: &mut std::slice::Iter<'a, String>,
) -> Result<&'a str> {
    match inline_val {
        Some(v) => Ok(v),
        None => next_value(iter, flag),
    }
}

fn next_value<'a>(iter: &mut std::slice::Iter<'a, String>, flag: &str) -> Result<&'a str> {
    match iter.next() {
        Some(v) => Ok(v.as_str()),
        None => bail!("Missing value after {}\n{}", flag, USAGE),
    }
}

fn reject_inline_value(arg: &str, inline_val: Option<&str>) -> Result<()> {
    if inline_val.is_some() {
        bail!("Unexpected value for flag: {}\n{}", arg, USAGE);
    }
    Ok(())
}

fn set_config_path(opts: &mut CliOptions, flag: &str, value: &str) -> Result<()> {
    if value.is_empty() {
        bail!("Empty path after {}", flag);
    }
    if opts.config_path.is_some() {
        bail!("{} given multiple times", CONFIG_FLAG_LONG);
    }
    opts.config_path = Some(PathBuf::from(value));
    Ok(())
}

fn set_control_socket(opts: &mut CliOptions, value: &str) -> Result<()> {
    if value.is_empty() {
        bail!("Empty path after {}", CONTROL_SOCKET_FLAG);
    }
    if opts.control.is_some() {
        bail!("Only one of --control-socket or --control-port may be specified");
    }
    opts.control = Some(ControlEndpoint::UnixSocket(PathBuf::from(value)));
    Ok(())
}

fn set_control_port(opts: &mut CliOptions, value: &str) -> Result<()> {
    if opts.control.is_some() {
        bail!("Only one of --control-socket or --control-port may be specified");
    }
    let port: u16 = value
        .parse()
        .map_err(|_| anyhow::anyhow!("Invalid port for --control-port: {value}"))?;
    opts.control = Some(ControlEndpoint::TcpPort(port));
    Ok(())
}

fn set_control_token(opts: &mut CliOptions, value: &str) -> Result<()> {
    if value.is_empty() {
        bail!("Empty value after {}", CONTROL_TOKEN_FLAG);
    }
    opts.control_token = Some(value.to_string());
    Ok(())
}

fn parse_archive_capacity(value: &str) -> Result<usize> {
    value
        .parse::<usize>()
        .map_err(|_| anyhow::anyhow!("Invalid --archive-capacity value: {value}"))
}

fn parse_rtc_datetime(value: &str) -> Result<RtcDateTime> {
    let normalized = value.trim().replace(' ', "T");
    let Some((date_part, time_part)) = normalized.split_once('T') else {
        bail!("Invalid --deterministic-rtc format (expected YYYY-MM-DDTHH:MM:SS): {value}");
    };
    let d: Vec<&str> = date_part.split('-').collect();
    let t: Vec<&str> = time_part.split(':').collect();
    if d.len() != 3 || t.len() != 3 {
        bail!("Invalid --deterministic-rtc format (expected YYYY-MM-DDTHH:MM:SS): {value}");
    }
    let year: i32 = d[0].parse()?;
    let month: u32 = d[1].parse()?;
    let day: u32 = d[2].parse()?;
    let hour: u32 = t[0].parse()?;
    let minute: u32 = t[1].parse()?;
    let second: u32 = t[2].parse()?;
    let valid_dt = chrono::NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(hour, minute, second));
    if valid_dt.is_none() {
        bail!("Invalid calendar date/time for --deterministic-rtc: {value}");
    }
    Ok(RtcDateTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn no_args_gives_none() {
        let opts = CliOptions::parse(&args(&[])).unwrap();
        assert!(opts.config_path.is_none());
        assert!(!opts.autostart);
        assert!(opts.control.is_none());
        assert!(!opts.paused);
    }

    #[test]
    fn long_flag_with_value() {
        let opts = CliOptions::parse(&args(&["--config", "a/b.toml"])).unwrap();
        assert_eq!(opts.config_path, Some(PathBuf::from("a/b.toml")));
    }

    #[test]
    fn short_flag_with_value() {
        let opts = CliOptions::parse(&args(&["-c", "x.toml"])).unwrap();
        assert_eq!(opts.config_path, Some(PathBuf::from("x.toml")));
    }

    #[test]
    fn long_flag_eq_value() {
        let opts = CliOptions::parse(&args(&["--config=y.toml"])).unwrap();
        assert_eq!(opts.config_path, Some(PathBuf::from("y.toml")));
    }

    #[test]
    fn autostart_short_and_long() {
        assert!(CliOptions::parse(&args(&["-a"])).unwrap().autostart);
        let opts = CliOptions::parse(&args(&["--autostart", "-c", "x.toml"])).unwrap();
        assert!(opts.autostart);
        assert_eq!(opts.config_path, Some(PathBuf::from("x.toml")));
    }

    #[test]
    fn control_port_and_debug_flags() {
        let opts = CliOptions::parse(&args(&[
            "--config",
            "test.toml",
            "--control-port",
            "0",
            "--paused",
            "--disk-readonly",
            "--deterministic-rtc",
            "1995-01-02T03:04:05",
            "--skip-sf2",
            "--disable-audio-synth",
            "--archive-capacity",
            "16",
        ]))
        .unwrap();
        assert!(opts.autostart);
        assert_eq!(opts.control, Some(ControlEndpoint::TcpPort(0)));
        assert!(opts.paused);
        assert!(opts.disk_readonly);
        assert!(opts.skip_sf2);
        assert!(opts.disable_audio_synth);
        assert_eq!(opts.archive_capacity, 16);
        assert_eq!(
            opts.deterministic_rtc,
            Some(RtcDateTime {
                year: 1995,
                month: 1,
                day: 2,
                hour: 3,
                minute: 4,
                second: 5,
            })
        );
    }

    #[test]
    fn control_socket_and_port_conflict() {
        assert!(CliOptions::parse(&args(&[
            "--control-socket",
            "/tmp/qb.sock",
            "--control-port",
            "9801"
        ]))
        .is_err());
    }

    #[test]
    fn missing_value_is_error() {
        assert!(CliOptions::parse(&args(&["--config"])).is_err());
        assert!(CliOptions::parse(&args(&["--control-port"])).is_err());
    }

    #[test]
    fn unknown_arg_is_error() {
        assert!(CliOptions::parse(&args(&["--rom", "a.img"])).is_err());
    }

    #[test]
    fn duplicate_config_is_error() {
        assert!(CliOptions::parse(&args(&["-c", "a.toml", "--config=b.toml"])).is_err());
    }

    #[test]
    fn empty_value_is_error() {
        assert!(CliOptions::parse(&args(&["--config="])).is_err());
    }

    #[test]
    fn help_detection() {
        assert!(CliOptions::wants_help(&args(&["-h"])));
        assert!(CliOptions::wants_help(&args(&["--help"])));
        assert!(!CliOptions::wants_help(&args(&["-c", "x.toml"])));
    }

    #[test]
    fn deterministic_rtc_validates_calendar_dates() {
        // Valid leap day
        let ok = CliOptions::parse(&args(&["--deterministic-rtc", "2024-02-29T23:59:59"]))
            .expect("2024-02-29 must be accepted");
        assert_eq!(
            ok.deterministic_rtc,
            Some(RtcDateTime {
                year: 2024,
                month: 2,
                day: 29,
                hour: 23,
                minute: 59,
                second: 59,
            })
        );

        // Invalid calendar dates must be rejected
        for bad in [
            "2024-02-31T00:00:00",
            "2023-02-29T00:00:00",
            "2024-04-31T12:00:00",
            "2024-01-01T24:00:00",
        ] {
            assert!(
                CliOptions::parse(&args(&["--deterministic-rtc", bad])).is_err(),
                "Expected error for invalid RTC datetime: {bad}"
            );
        }
    }
}
