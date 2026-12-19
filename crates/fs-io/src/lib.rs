//! Opening and saving files: .xlsx (through `fs-calc`, which owns IronCalc's
//! importer and exporter, plus [`keep`] for the parts IronCalc drops) and
//! .csv ([`csv`], our own), the recent-files list and crash recovery.
//!
//! Everything here is blocking: the app calls it from a worker thread.
//! Panics in the engine or here become errors, never a crash.

pub mod csv;
pub mod keep;
pub mod recent;
pub mod recovery;
mod xml;

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use fs_calc::{Engine, IronCalcEngine, panic_message};

pub use csv::{CsvFormat, Encoding};
pub use keep::Kept;

/// A file format we open and save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileFormat {
    Xlsx,
    Csv(CsvFormat),
}

impl FileFormat {
    /// The format a file name says (`.xlsx`, `.csv`, `.txt` as CSV).
    pub fn from_path(path: &Path) -> Option<FileFormat> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "xlsx" => Some(FileFormat::Xlsx),
            "csv" | "txt" | "tsv" => Some(FileFormat::Csv(CsvFormat {
                delimiter: if ext == "tsv" { '\t' } else { ',' },
                ..CsvFormat::default()
            })),
            _ => None,
        }
    }

    /// Whether it keeps only one sheet's values (CSV).
    pub fn is_csv(self) -> bool {
        matches!(self, FileFormat::Csv(_))
    }

    /// Its usual file extension.
    pub fn extension(self) -> &'static str {
        match self {
            FileFormat::Xlsx => "xlsx",
            FileFormat::Csv(_) => "csv",
        }
    }
}

/// How far opening a file got.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Progress {
    /// Reading the file: the share read.
    Reading(f64),
    /// Reading the workbook's contents (no share known).
    Loading,
    /// Filling cells from a CSV file: the share done.
    Filling(f64),
}

/// A file read into a workbook.
pub struct Opened {
    pub engine: IronCalcEngine,
    pub format: FileFormat,
    /// What saving puts back, and what it loses (.xlsx).
    pub kept: Kept,
    /// The sheet to show first.
    pub active_sheet: u32,
    /// Things the user should hear about (values left out, …).
    pub notes: Vec<String>,
}

/// The name of a workbook read from `path`: its file name without the
/// extension (`Budget` for `C:\Budget.xlsx`), as Excel's title bar shows.
pub fn workbook_name(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Book1".to_owned())
}

/// Opens `path`: an .xlsx workbook, or a CSV file (by extension; other
/// files by their content). `progress` hears how far it got.
pub fn open(path: &Path, progress: &mut dyn FnMut(Progress)) -> Result<Opened, String> {
    let bytes = read_file(path, progress)?;
    let name = workbook_name(path);
    let format = FileFormat::from_path(path).unwrap_or(if bytes.starts_with(b"PK\x03\x04") {
        FileFormat::Xlsx
    } else {
        FileFormat::Csv(CsvFormat::default())
    });
    catch_unwind(AssertUnwindSafe(|| match format {
        FileFormat::Xlsx => open_xlsx(&bytes, &name, progress),
        FileFormat::Csv(_) => open_csv(&bytes, &name, progress),
    }))
    .unwrap_or_else(|payload| {
        Err(format!(
            "The file couldn't be read (it failed: {}).",
            panic_message(payload.as_ref())
        ))
    })
}

fn read_file(path: &Path, progress: &mut dyn FnMut(Progress)) -> Result<Vec<u8>, String> {
    let mut file = File::open(path).map_err(|e| io_message(path, &e))?;
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut bytes = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
    let mut chunk = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut chunk).map_err(|e| io_message(path, &e))?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..n]);
        if size > 0 {
            progress(Progress::Reading(bytes.len() as f64 / size as f64));
        }
    }
    Ok(bytes)
}

fn open_xlsx(
    bytes: &[u8],
    name: &str,
    progress: &mut dyn FnMut(Progress),
) -> Result<Opened, String> {
    progress(Progress::Loading);
    let engine = IronCalcEngine::from_xlsx(bytes, name).map_err(|e| e.to_string())?;
    let kept = Kept::read(bytes);
    let sheets = u32::try_from(engine.sheet_names().len()).unwrap_or(1);
    let active_sheet = if kept.active_sheet < sheets {
        kept.active_sheet
    } else {
        0
    };
    Ok(Opened {
        engine,
        format: FileFormat::Xlsx,
        kept,
        active_sheet,
        notes: Vec::new(),
    })
}

fn open_csv(
    bytes: &[u8],
    name: &str,
    progress: &mut dyn FnMut(Progress),
) -> Result<Opened, String> {
    let (text, encoding) = csv::decode(bytes);
    let delimiter = csv::detect_delimiter(&text);
    let records = csv::parse(&text, delimiter, |f| progress(Progress::Filling(f * 0.3)));
    drop(text);
    let mut engine = IronCalcEngine::new_empty().map_err(|e| e.to_string())?;
    // Excel names the sheet after the file.
    let sheet_name = sheet_name_for(name);
    if let Err(err) = engine.rename_sheet(0, &sheet_name) {
        log::warn!("could not name the sheet {sheet_name:?}: {err}");
    }
    let dropped = csv::fill(&mut engine, 0, &records, |f| {
        progress(Progress::Filling(0.3 + f * 0.7));
    });
    let mut notes = Vec::new();
    if dropped > 0 {
        notes.push(format!(
            "{dropped} values past the sheet's last row or column ({} rows, {} columns) were left out.",
            fs_calc::MAX_ROWS,
            fs_calc::MAX_COLS
        ));
    }
    Ok(Opened {
        engine,
        format: FileFormat::Csv(CsvFormat {
            encoding,
            delimiter,
        }),
        kept: Kept::default(),
        active_sheet: 0,
        notes,
    })
}

/// A valid sheet name from a file name: Excel's forbidden characters
/// dropped, at most 31 characters.
fn sheet_name_for(name: &str) -> String {
    let clean: String = name
        .chars()
        .filter(|c| !matches!(c, '[' | ']' | ':' | '*' | '?' | '/' | '\\'))
        .take(31)
        .collect();
    let clean = clean.trim_matches('\'').to_owned();
    if clean.is_empty() {
        "Sheet1".to_owned()
    } else {
        clean
    }
}

/// What to give the workbook's recalculation job so it writes `format`:
/// the engine's .xlsx bytes, or `sheet` as CSV. Runs on the worker while
/// the engine is out; [`write_file`] finishes the work without it.
pub fn exporter(
    format: FileFormat,
    sheet: u32,
) -> impl FnOnce(&dyn Engine) -> Result<Vec<u8>, String> + Send + 'static {
    move |engine: &dyn Engine| match format {
        FileFormat::Xlsx => engine.to_xlsx().map_err(|e| e.to_string()),
        FileFormat::Csv(csv_format) => {
            let text = csv::write(engine, sheet, csv_format.delimiter)?;
            Ok(csv::encode(&text, csv_format.encoding))
        }
    }
}

/// Writes what [`exporter`] made to `path`: for .xlsx, with what `kept`
/// holds put back. The file is replaced only once the new one is
/// completely written (a failure leaves the old one as it was).
pub fn write_file(
    path: &Path,
    format: FileFormat,
    bytes: Vec<u8>,
    kept: Option<&Kept>,
) -> Result<(), String> {
    let nothing_kept = Kept::default();
    let bytes = match format {
        // Always through `merge_into`: it also turns IronCalc's own error
        // values into ones Excel opens.
        FileFormat::Xlsx => {
            let kept = kept.unwrap_or(&nothing_kept);
            catch_unwind(AssertUnwindSafe(|| kept.merge_into(bytes)))
                .unwrap_or_else(|p| Err(panic_message(p.as_ref())))
                .map_err(|why| format!("The file couldn't be finished: {why}"))?
        }
        FileFormat::Csv(_) => bytes,
    };
    replace_file(path, &bytes).map_err(|e| io_message(path, &e))
}

/// Writes `bytes` to a temporary file next to `path`, then puts it in
/// `path`'s place.
pub fn replace_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = dir.join(format!("~${name}.{}.tmp", std::process::id()));
    let written = (|| {
        let mut file = File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(err) = written {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }
    Ok(())
}

/// A file error as the user should read it.
pub fn io_message(path: &Path, err: &io::Error) -> String {
    let name = path.display();
    match err.kind() {
        io::ErrorKind::NotFound => format!(
            "Sorry, we couldn't find {name}. Is it possible it was moved, renamed or deleted?"
        ),
        io::ErrorKind::PermissionDenied => format!(
            "FastSpreadsheet can't write to {name}. The file may be read-only or open in another program (such as Excel), or you may not have permission to change it."
        ),
        _ => format!("{name}: {err}"),
    }
}

/// Where the app keeps its own files (`%APPDATA%\FastSpreadsheet`).
pub fn app_data_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("FastSpreadsheet"))
}

/// Where AutoRecover files go (`%LOCALAPPDATA%\FastSpreadsheet\Recovery`).
pub fn recovery_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|d| PathBuf::from(d).join("FastSpreadsheet").join("Recovery"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_by_extension() {
        assert_eq!(
            FileFormat::from_path(Path::new("a.XLSX")),
            Some(FileFormat::Xlsx)
        );
        assert!(FileFormat::from_path(Path::new("a.csv")).is_some_and(FileFormat::is_csv));
        assert_eq!(
            FileFormat::from_path(Path::new("a.tsv")),
            Some(FileFormat::Csv(CsvFormat {
                delimiter: '\t',
                ..CsvFormat::default()
            }))
        );
        assert_eq!(FileFormat::from_path(Path::new("a.xls")), None);
        assert_eq!(
            workbook_name(Path::new(r"C:\x\Budget 2026.xlsx")),
            "Budget 2026"
        );
        assert_eq!(sheet_name_for("a[1]: b?"), "a1 b");
        assert_eq!(sheet_name_for("'"), "Sheet1");
        assert_eq!(sheet_name_for(&"x".repeat(40)).len(), 31);
    }
}
