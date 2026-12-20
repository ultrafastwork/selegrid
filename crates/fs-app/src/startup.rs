//! Command-line options and the startup measurement.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::bench::ScrollBench;

/// What the command line asked for.
#[derive(Debug, Default, PartialEq)]
pub struct Options {
    /// `--startup-bench <file>`: append the time to the first frame to
    /// `file`, then quit.
    pub startup_bench: Option<PathBuf>,
    /// `--scroll-bench <file> [--bench-rows N] [--bench-cols N]
    /// [--bench-formatted] [--bench-rules]`: fill a sheet (with fonts, fills,
    /// borders and number formats; with conditional formats), scroll it, write
    /// the frame costs to `file`, then quit. With a file to open it scrolls
    /// that one (`--bench-no-pictures`: without drawing its pictures).
    /// `--bench-zoom N`: at N percent.
    pub scroll_bench: Option<ScrollBench>,
    /// `--chart-images <folder>`: write a picture of every chart of the
    /// file to open into `folder`, then quit.
    pub chart_images: Option<PathBuf>,
    /// `--window-size WxH`: the window's size in points (default 1200x800).
    pub window_size: Option<(i32, i32)>,
    /// A file to open (what Explorer passes when a file is opened with
    /// the app).
    pub file: Option<PathBuf>,
}

/// Reads the options from `args` (without the program name). Unknown
/// arguments are returned as an error message for the caller to report.
pub fn parse_args(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Options, String> {
    let mut options = Options::default();
    let (mut rows, mut cols) = (1_000_000u32, 10u32);
    let (mut formatted, mut rules, mut pictures) = (false, false, true);
    let mut zoom = 100;
    let mut window = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().ok_or_else(|| format!("{name} needs a value"));
        let number = |name: &str, v: std::ffi::OsString, max: u32| {
            v.to_str()
                .and_then(|s| s.parse::<u32>().ok())
                .filter(|n| (1..=max).contains(n))
                .ok_or_else(|| format!("{name} needs a number from 1 to {max}"))
        };
        match arg.to_str() {
            Some("--startup-bench") => {
                options.startup_bench = Some(PathBuf::from(value("--startup-bench")?));
            }
            Some("--chart-images") => {
                options.chart_images = Some(PathBuf::from(value("--chart-images")?));
            }
            Some("--scroll-bench") => {
                options.scroll_bench = Some(ScrollBench {
                    out: PathBuf::from(value("--scroll-bench")?),
                    rows: 0,
                    cols: 0,
                    formatted: false,
                    rules: false,
                    pictures: true,
                    zoom: 100,
                });
            }
            Some("--bench-rows") => {
                rows = number("--bench-rows", value("--bench-rows")?, fs_calc::MAX_ROWS)?
            }
            Some("--bench-cols") => {
                cols = number("--bench-cols", value("--bench-cols")?, fs_calc::MAX_COLS)?
            }
            Some("--bench-zoom") => {
                zoom = number("--bench-zoom", value("--bench-zoom")?, 400)?;
            }
            Some("--bench-formatted") => formatted = true,
            Some("--bench-rules") => rules = true,
            Some("--bench-no-pictures") => pictures = false,
            Some("--window-size") => window = Some(parse_size(&value("--window-size")?)?),
            Some(flag) if flag.starts_with("--") => {
                return Err(format!("unknown argument {flag}"));
            }
            _ if options.file.is_none() => options.file = Some(PathBuf::from(arg)),
            _ => return Err(format!("unexpected argument {}", arg.to_string_lossy())),
        }
    }
    if let Some(bench) = &mut options.scroll_bench {
        bench.rows = rows;
        bench.cols = cols;
        bench.formatted = formatted;
        bench.rules = rules;
        bench.pictures = pictures;
        bench.zoom = zoom;
    }
    options.window_size = window;
    Ok(options)
}

/// `WIDTHxHEIGHT` in points, each from 200 to 8000.
fn parse_size(value: &std::ffi::OsStr) -> Result<(i32, i32), String> {
    let err = || "--window-size needs WIDTHxHEIGHT, such as 2560x1440".to_owned();
    let text = value.to_str().ok_or_else(err)?;
    let (w, h) = text.split_once(['x', 'X']).ok_or_else(err)?;
    let parse = |s: &str| {
        s.trim()
            .parse::<i32>()
            .ok()
            .filter(|n| (200..=8000).contains(n))
            .ok_or_else(err)
    };
    Ok((parse(w)?, parse(h)?))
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
                startup_bench: Some(PathBuf::from("out.txt")),
                ..Options::default()
            })
        );
        assert!(parse_args(args(&["--startup-bench"])).is_err());
        assert!(parse_args(args(&["--nope"])).is_err());
    }

    #[test]
    fn scrolls_a_file_with_or_without_its_pictures() {
        let parsed = parse_args(args(&[
            "--scroll-bench",
            "o",
            "a.xlsx",
            "--bench-no-pictures",
        ]));
        let Ok(options) = parsed else {
            panic!("{parsed:?}")
        };
        assert_eq!(options.file, Some(PathBuf::from("a.xlsx")));
        assert_eq!(options.scroll_bench.map(|b| b.pictures), Some(false));
    }

    #[test]
    fn parses_a_file_to_open() {
        assert_eq!(
            parse_args(args(&[r"C:\a b\Budget.xlsx"])).map(|o| o.file),
            Ok(Some(PathBuf::from(r"C:\a b\Budget.xlsx")))
        );
        assert!(parse_args(args(&["a.xlsx", "b.xlsx"])).is_err());
    }

    #[test]
    fn parses_scroll_bench() {
        let parsed = parse_args(args(&["--scroll-bench", "s.txt", "--bench-rows", "5000"]));
        assert_eq!(
            parsed.map(|o| o.scroll_bench),
            Ok(Some(ScrollBench {
                out: PathBuf::from("s.txt"),
                rows: 5000,
                cols: 10,
                formatted: false,
                rules: false,
                pictures: true,
                zoom: 100,
            }))
        );
        assert!(parse_args(args(&["--scroll-bench", "s", "--bench-rows", "0"])).is_err());
        assert!(parse_args(args(&["--scroll-bench", "s", "--bench-cols", "x"])).is_err());
    }

    #[test]
    fn parses_window_size() {
        let parsed = parse_args(args(&["--window-size", "2560x1440"]));
        assert_eq!(parsed.map(|o| o.window_size), Ok(Some((2560, 1440))));
        assert!(parse_args(args(&["--window-size", "10x10"])).is_err());
        assert!(parse_args(args(&["--window-size", "big"])).is_err());
    }
}
