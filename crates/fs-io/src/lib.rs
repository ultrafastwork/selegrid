//! Opening and saving files: .xlsx (through `fs-calc`, which owns IronCalc's
//! importer and exporter, plus [`keep`] for the parts IronCalc drops) and
//! .csv ([`csv`], our own), the recent-files list and crash recovery.
//!
//! Everything here is blocking: the app calls it from a worker thread.
//! Panics in the engine or here become errors, never a crash.

pub mod chart;
pub mod clipboard;
pub mod csv;
mod drawing;
pub mod keep;
pub mod picture;
pub mod picture_copy;
pub mod recent;
pub mod recovery;
mod shift;
mod source;
mod xml;

use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use fs_calc::{Engine, IronCalcEngine, panic_message};
use fs_calc::{Exported, Views};

pub use fs_calc::APP_NAME;

pub use csv::{CsvFormat, Encoding};
pub use keep::Kept;
pub use source::Source;
use source::{Held, Past, ReadAt};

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
    /// Reading a file into memory first (CSV, or an .xlsx that can't be
    /// held open): the share read.
    Reading(f64),
    /// Reading the workbook's contents: the share done.
    Loading(f64),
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
    /// The file, held open: saving copies what was kept from it.
    pub source: Option<Source>,
}

/// Where the parts kept from an .xlsx file (pictures, charts, …) stay
/// while it is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepParts {
    /// In the file, held open so no one changes it (as Excel does); in
    /// memory when someone else has it open for writing.
    InFile,
    /// In memory (a file that may go away, like an AutoRecover copy).
    InMemory,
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
    open_with(path, KeepParts::InFile, progress)
}

/// [`open`], choosing where what is kept from an .xlsx file stays.
pub fn open_with(
    path: &Path,
    keep: KeepParts,
    progress: &mut dyn FnMut(Progress),
) -> Result<Opened, String> {
    let xlsx_by_name = FileFormat::from_path(path) == Some(FileFormat::Xlsx);
    let source = match keep {
        KeepParts::InFile if xlsx_by_name => match Source::lock(path) {
            Ok(source) => Some(source),
            Err(err) => {
                log::info!(
                    "{} stays unlocked ({err}): kept parts go in memory",
                    path.display()
                );
                None
            }
        },
        _ => None,
    };
    let name = workbook_name(path);
    if let Some(source) = source {
        // Read from the held file a part at a time: a file of pictures
        // needn't pass through memory.
        let read = catch_unwind(AssertUnwindSafe(|| {
            let held = source.now();
            read_xlsx(
                ReadAt::new(held.file()),
                ReadAt::new(held.file()),
                &name,
                true,
                progress,
            )
        }))
        .unwrap_or_else(|payload| {
            Err(CouldNotRead::Engine(format!(
                "The file couldn't be read (it failed: {}).",
                panic_message(payload.as_ref())
            )))
        });
        let (engine, kept) = read.map_err(|why| match why {
            CouldNotRead::Engine(why) => why,
            CouldNotRead::File(why) => io_message(path, &why),
        })?;
        return Ok(opened_xlsx(engine, kept, Some(source)));
    }
    let bytes = read_file(path, progress)?;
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

/// Why an .xlsx file couldn't be read.
enum CouldNotRead {
    /// What the engine said, for the user.
    Engine(String),
    /// Reading the file itself failed.
    File(io::Error),
}

impl From<String> for CouldNotRead {
    fn from(why: String) -> Self {
        CouldNotRead::Engine(why)
    }
}

/// Reads the workbook from `cells` and what to keep from `kept_file`
/// (two readers of the same file), at the same time.
fn read_xlsx<R: Read + Seek + Send>(
    mut cells: R,
    kept_file: R,
    name: &str,
    parts_in_file: bool,
    progress: &mut dyn FnMut(Progress),
) -> Result<(IronCalcEngine, Kept), CouldNotRead> {
    progress(Progress::Loading(0.0));
    // A file that can't be read at all is a file error, not a damaged one.
    cells
        .read_exact(&mut [0u8; 1])
        .and_then(|_| cells.seek(SeekFrom::Start(0)))
        .map_err(CouldNotRead::File)?;
    std::thread::scope(|scope| {
        let kept = scope.spawn(|| Kept::read_from(kept_file, parts_in_file));
        let engine = IronCalcEngine::read_xlsx_from(&mut cells, name, &mut |f| {
            progress(Progress::Loading(f))
        });
        let kept = kept.join().map_err(|p| panic_message(p.as_ref()))?;
        Ok((engine.map_err(|e| e.to_string())?, kept))
    })
}

fn open_xlsx(
    bytes: &[u8],
    name: &str,
    progress: &mut dyn FnMut(Progress),
) -> Result<Opened, String> {
    let cursor = || io::Cursor::new(bytes);
    let (engine, kept) =
        read_xlsx(cursor(), cursor(), name, false, progress).map_err(|why| match why {
            CouldNotRead::Engine(why) => why,
            CouldNotRead::File(why) => why.to_string(),
        })?;
    Ok(opened_xlsx(engine, kept, None))
}

fn opened_xlsx(mut engine: IronCalcEngine, mut kept: Kept, source: Option<Source>) -> Opened {
    kept.give_drawings(&mut engine);
    let sheets = u32::try_from(engine.sheet_names().len()).unwrap_or(1);
    let active_sheet = if kept.active_sheet < sheets {
        kept.active_sheet
    } else {
        0
    };
    Opened {
        engine,
        format: FileFormat::Xlsx,
        kept,
        active_sheet,
        notes: Vec::new(),
        source,
    }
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
        source: None,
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

/// What to give the workbook's recalculation job so it saves `format`: a
/// copy of the workbook to write as .xlsx (quick: input waits only for the
/// copy), or `sheet` as CSV. Runs on the worker while the engine is out;
/// [`write_file`] does the rest without it.
pub fn exporter(
    format: FileFormat,
    sheet: u32,
) -> impl FnOnce(&dyn Engine) -> Result<Exported, String> + Send + 'static {
    let views = Views {
        active: sheet,
        ..Views::default()
    };
    exporter_showing(format, views)
}

/// [`exporter`], with the sheets shown as `views` says; the one in front is
/// the one a CSV file gets.
pub fn exporter_showing(
    format: FileFormat,
    views: Views,
) -> impl FnOnce(&dyn Engine) -> Result<Exported, String> + Send + 'static {
    let sheet = views.active;
    move |engine: &dyn Engine| match format {
        FileFormat::Xlsx => engine
            .save_snapshot()
            .map(|mut snapshot| {
                snapshot.show(views);
                Exported::Xlsx(Box::new(snapshot))
            })
            .map_err(|e| e.to_string()),
        FileFormat::Csv(csv_format) => {
            let text = csv::write(engine, sheet, csv_format.delimiter)?;
            Ok(Exported::Bytes(csv::encode(&text, csv_format.encoding)))
        }
    }
}

/// The .xlsx file for `exported`, with what `kept` holds put back (the
/// parts still in the original file read from `source`), zipped into
/// `out`. Also returns the parts of the original file that aren't in the
/// new one as they were.
fn write_xlsx<W: Write>(
    exported: Exported,
    kept: &Kept,
    source: Option<&Held>,
    out: W,
) -> Result<(W, Vec<String>), String> {
    let Exported::Xlsx(snapshot) = exported else {
        return Err("the workbook wasn't exported as .xlsx".to_owned());
    };
    let mut package = snapshot.write().map_err(|e| e.to_string())?;
    let adjusted = kept
        .adjusted(&package.changes, &package.drawings, &package.charts, source)
        .map_err(|why| format!("The file couldn't be finished: {why}"))?;
    adjusted
        .merge(&mut package)
        .map_err(|why| format!("The file couldn't be finished: {why}"))?;
    let out = adjusted
        .write(&package, out, source)
        .map_err(|why| format!("The file couldn't be finished: {why}"))?;
    Ok((out, kept.changed_in(&adjusted)))
}

/// The .xlsx file's bytes, for an AutoRecover copy (see [`write_file`]).
pub fn xlsx_bytes(
    exported: Exported,
    kept: &Kept,
    source: Option<&Source>,
) -> Result<Vec<u8>, String> {
    catch_unwind(AssertUnwindSafe(|| {
        let held = source.map(Source::now);
        write_xlsx(exported, kept, held.as_deref(), io::Cursor::new(Vec::new()))
            .map(|(out, _)| out.into_inner())
    }))
    .unwrap_or_else(|p| Err(panic_message(p.as_ref())))
}

/// Writes what [`exporter`] made to `path`, on a worker thread: for .xlsx,
/// with what `kept` holds put back, the parts still in the original file
/// read from `source`, which then holds the new file instead. The file is
/// replaced only once the new one is completely written (a failure leaves
/// the old one as it was).
pub fn write_file(
    path: &Path,
    format: FileFormat,
    exported: Exported,
    kept: Option<&Kept>,
    source: Option<&Source>,
) -> Result<(), String> {
    catch_unwind(AssertUnwindSafe(|| match (format, exported) {
        (FileFormat::Csv(_), Exported::Bytes(bytes)) => {
            replace_file(path, &bytes).map_err(|e| io_message(path, &e))
        }
        (FileFormat::Xlsx, exported) => {
            let nothing_kept = Kept::default();
            let kept = kept.unwrap_or(&nothing_kept);
            let held = source.map(Source::now);
            let mut past = Past::default();
            let new_lock = replace_file_with(path, held.is_some(), |file| {
                let out = BufWriter::with_capacity(1 << 20, file);
                let (out, changed) = write_xlsx(exported, kept, held.as_deref(), out)?;
                if let Some(held) = &held {
                    past = held.past_after(path, changed)?;
                }
                out.into_inner().map(|_| ()).map_err(|e| e.to_string())
            })?;
            // The new file holds the kept parts now: keep it open instead,
            // with the parts it has changed as they were.
            if let (Some(source), Some(new_lock)) = (source, new_lock) {
                source.replace(new_lock, path, past);
            }
            Ok(())
        }
        (FileFormat::Csv(_), Exported::Xlsx(_)) => {
            Err("the workbook wasn't exported as CSV".to_owned())
        }
    }))
    .unwrap_or_else(|p| Err(panic_message(p.as_ref())))
}

/// Writes `bytes` to a temporary file next to `path`, then puts it in
/// `path`'s place.
pub fn replace_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = temp_path(path);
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

/// Where a new version of `path` is written before it takes its place.
fn temp_path(path: &Path) -> PathBuf {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    dir.join(format!("~${name}.{}.tmp", std::process::id()))
}

/// Has `write` fill a temporary file next to `path`, then puts it in
/// `path`'s place; with `lock`, returns the new file held open (see
/// [`Source`]). Errors are for the user.
fn replace_file_with(
    path: &Path,
    lock: bool,
    write: impl FnOnce(&mut File) -> Result<(), String>,
) -> Result<Option<File>, String> {
    let temp = temp_path(path);
    let fail = |why: String| {
        let _ = fs::remove_file(&temp);
        why
    };
    let mut file = File::create(&temp).map_err(|e| io_message(path, &e))?;
    write(&mut file).map_err(fail)?;
    file.sync_all().map_err(|e| fail(io_message(path, &e)))?;
    drop(file);
    // Held before the rename, so nothing can change it in between.
    let held = if lock {
        match source::hold(&temp) {
            Ok(file) => Some(file),
            Err(err) => {
                log::warn!("could not hold {} open: {err}", path.display());
                None
            }
        }
    } else {
        None
    };
    if let Err(err) = fs::rename(&temp, path) {
        drop(held);
        return Err(fail(io_message(path, &err)));
    }
    Ok(held)
}

/// A file error as the user should read it.
pub fn io_message(path: &Path, err: &io::Error) -> String {
    let name = path.display();
    match err.kind() {
        io::ErrorKind::NotFound => format!(
            "Sorry, we couldn't find {name}. Is it possible it was moved, renamed or deleted?"
        ),
        io::ErrorKind::PermissionDenied => format!(
            "{APP_NAME} can't write to {name}. The file may be read-only or open in another program (such as Excel), or you may not have permission to change it."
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
