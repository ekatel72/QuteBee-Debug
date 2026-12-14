use anyhow::{bail, Result};
use std::path::PathBuf;

pub const CONFIG_FLAG_SHORT: &str = "-c";
pub const CONFIG_FLAG_LONG: &str = "--config";
const AUTOSTART_FLAG_SHORT: &str = "-a";
const AUTOSTART_FLAG_LONG: &str = "--autostart";
const HELP_FLAG_SHORT: &str = "-h";
const HELP_FLAG_LONG: &str = "--help";

const USAGE: &str =
    "Usage: qutebee-debug [-c | --config <PATH>] [-a | --autostart] [-h | --help]\n  \
-c, --config <PATH>  Path to config.toml (no fallback search)\n  \
-a, --autostart      Skip settings window and start emulation immediately\n  \
-h, --help           Show this help";

#[derive(Debug, Default)]
pub struct CliOptions {
    pub config_path: Option<PathBuf>,
    pub autostart: bool,
}

impl CliOptions {
    pub fn wants_help(args: &[String]) -> bool {
        args.iter()
            .any(|a| a == HELP_FLAG_SHORT || a == HELP_FLAG_LONG)
    }

    pub fn usage() -> &'static str {
        USAGE
    }

    pub fn parse(args: &[String]) -> Result<CliOptions> {
        let mut opts = CliOptions::default();
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            if arg == CONFIG_FLAG_SHORT || arg == CONFIG_FLAG_LONG {
                let value = match iter.next() {
                    Some(v) => v,
                    None => bail!("Missing path after {}\n{}", arg, USAGE),
                };
                set_config_path(&mut opts, arg, value)?;
            } else if let Some(value) = arg.strip_prefix("--config=") {
                set_config_path(&mut opts, CONFIG_FLAG_LONG, value)?;
            } else if arg == AUTOSTART_FLAG_SHORT || arg == AUTOSTART_FLAG_LONG {
                opts.autostart = true;
            } else {
                bail!("Unknown argument: {}\n{}", arg, USAGE);
            }
        }
        Ok(opts)
    }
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
    fn missing_value_is_error() {
        assert!(CliOptions::parse(&args(&["--config"])).is_err());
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
}
