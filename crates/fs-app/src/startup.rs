//! Command-line options and the startup measurement.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// What the command line asked for.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// `--startup-bench <file>`: append the time to the first frame to
    /// `file`, then quit.
    pub startup_bench: Option<PathBuf>,
}

/// Reads the options from `args` (without the program name). Unknown
/// arguments are returned as an error message for the caller to report.
pub fn parse_args(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--startup-bench") => match args.next() {
                Some(path) => options.startup_bench = Some(PathBuf::from(path)),
                None => return Err("--startup-bench needs a file path".to_owned()),
            },
            _ => return Err(format!("unknown argument {}", arg.to_string_lossy())),
        }
    }
    Ok(options)
}

/// Appends one measurement, in milliseconds, as a line of `path`.
pub fn append_measurement(path: &Path, ms: f64) -> io::Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{ms:.1}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<std::ffi::OsString> {
        list.iter().map(Into::into).collect()
    }

    #[test]
    fn parses_no_arguments() {
        assert_eq!(parse_args(args(&[])), Ok(Options::default()));
    }

    #[test]
    fn parses_startup_bench() {
        assert_eq!(
            parse_args(args(&["--startup-bench", "out.txt"])),
            Ok(Options {
                startup_bench: Some(PathBuf::from("out.txt"))
            })
        );
        assert!(parse_args(args(&["--startup-bench"])).is_err());
        assert!(parse_args(args(&["--nope"])).is_err());
    }
}
