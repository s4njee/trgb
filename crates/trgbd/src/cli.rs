use std::ffi::OsString;
use std::path::PathBuf;

pub const USAGE: &str = "Usage: trgbd [-v] [-n] [-c PATH] [--replay FILE] | trgbd --probe\n\
  -v, --verbose     Log colour changes to stderr\n\
  -n, --dry-run     Read live Tctl without opening the HID controller\n\
  -c, --config PATH Use a specific TOML file\n\
  --replay FILE     Run an offline trace without opening the controller or socket\n\
  --probe           Check the controller and temperature without writing or binding a socket\n\
  -h, --help        Show this help\n\
Trace rows: TCTL_MILLICELSIUS or ELAPSED_MS TCTL_MILLICELSIUS [CPU_USAGE_PCT].";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub verbose: bool,
    pub dry_run: bool,
    pub config: Option<PathBuf>,
    pub replay: Option<PathBuf>,
    pub probe: bool,
}

pub fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Option<Options>, String> {
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-v" | "--verbose") => options.verbose = true,
            Some("-n" | "--dry-run") => options.dry_run = true,
            Some("-c" | "--config") => {
                options.config = Some(args.next().ok_or("missing config path")?.into());
            }
            Some("--replay") => {
                options.replay = Some(args.next().ok_or("missing replay path")?.into());
            }
            Some("--probe") => options.probe = true,
            Some("-h" | "--help") => return Ok(None),
            _ => return Err(format!("unknown argument {:?}", arg)),
        }
    }
    if options.probe
        && (options.replay.is_some()
            || options.dry_run
            || options.config.is_some()
            || options.verbose)
    {
        return Err("--probe must be used by itself".into());
    }
    Ok(Some(options))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_paths_and_all_supported_flags() {
        let args = ["-v", "-n", "-c", "custom path", "--replay", "trace"];
        let options = parse(args.into_iter().map(OsString::from))
            .unwrap()
            .unwrap();
        assert_eq!(
            options,
            Options {
                verbose: true,
                dry_run: true,
                config: Some("custom path".into()),
                replay: Some("trace".into()),
                probe: false,
            }
        );
    }

    #[test]
    fn rejects_unknown_and_incomplete_arguments() {
        assert!(parse(["-q"].into_iter().map(OsString::from)).is_err());
        assert!(parse(["--replay"].into_iter().map(OsString::from)).is_err());
        assert!(parse(["--probe", "-n"].into_iter().map(OsString::from)).is_err());
        assert!(
            parse(["--help"].into_iter().map(OsString::from))
                .unwrap()
                .is_none()
        );
    }
}
