//! Opening an .xlsx file fast: IronCalc's importer reads everything but the
//! cells (styles, names, tables, conditional formats, column widths, merged
//! cells, links, …) from a copy of the package whose sheets have no rows,
//! while the rows, nearly all of a big file, are cut into blocks and read on
//! every core ([`super::cells`]), then put into the sheets in file order
//! ([`super::assemble`]). The result is the `Workbook` IronCalc's importer
//! would build (checked cell by cell in the tests).

use std::collections::HashMap;
use std::io::{Cursor, Read, Seek, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, sync_channel};
use std::sync::{Arc, Mutex};

use ironcalc::base::expressions::parser::{DefinedNameS, new_parser_english};
use ironcalc::base::types::{Cell, Table, Workbook};
use memchr::memmem;
use zip::ZipArchive;
use zip::write::{SimpleFileOptions, ZipWriter};

use crate::cond::{COND_EXT, CondFormats};
use crate::filter::AutoFilter;
use crate::page::{PAGE_ELEMENTS, PageSetup};
use crate::valid::{VALID_EXT, Validations};

use super::assemble::{SheetBuild, SheetFormulas, StringTable};
use super::cells::{Block, SheetContext, read_block, read_shared_strings};
use super::tree;
use super::xml::{Tok, Tokens, attr_value, attrs};

/// About this much of a sheet's XML goes to a worker at a time.
const BLOCK: usize = 1 << 20;
/// Read from the zip this much at a time.
const CHUNK: usize = 1 << 20;

/// A workbook read from a file, with the formula texts to write back.
pub struct ReadWorkbook {
    pub workbook: Workbook,
    /// By worksheet index.
    pub formulas: Vec<SheetFormulas>,
    /// The file's styles, read by us (`None`: they couldn't be).
    pub styles: Option<crate::style::StyleBook>,
    /// By worksheet index: its AutoFilter.
    pub rules: Vec<SheetRules>,
}

/// The rules of one sheet that this crate reads and writes itself.
#[derive(Debug, Clone, Default)]
pub struct SheetRules {
    pub filter: Option<AutoFilter>,
    pub conds: Option<CondFormats>,
    pub valids: Option<Validations>,
    /// The default row height (points) and column width (characters), if
    /// the file says them, and the digits it has instead of the latter.
    pub defaults: (Option<f64>, Option<f64>, f64),
    pub page: Option<PageSetup>,
    /// Its `<sheetView>` (the first: the workbook's first window).
    pub view: Option<tree::Elem>,
}

/// The sheet elements the engine reads and writes itself ([`take_rules`]).
const OWN_RULES: [&str; 4] = [
    "autoFilter",
    "conditionalFormatting",
    "dataValidations",
    "extLst",
];

/// Takes the rules this crate owns out of a sheet's XML around its rows.
fn take_rules(split: &mut Split) -> Result<SheetRules, String> {
    let root = tree::root_of(&split.head)?;
    let defaults = default_sizes(&split.head)?;
    let view = tree::find(&split.head, &root, "sheetView")?;
    let properties = tree::find(&split.head, &root, "sheetPr")?;
    let properties = properties.as_ref().and_then(|p| p.child("pageSetUpPr"));
    let part = if split.tail.is_empty() {
        &mut split.head
    } else {
        &mut split.tail
    };
    let page = PageSetup::from_xml(tree::take(part, &root, &PAGE_ELEMENTS)?, properties);
    let mut found = tree::take(part, &root, &OWN_RULES)?;
    // The other entries of xtLst mean nothing to IronCalc; `sg-io` keeps
    // them from the file.
    let ext = |uri: &str| {
        found
            .iter()
            .filter(|e| e.local() == "extLst")
            .flat_map(|e| &e.children)
            .find(|x| x.attr("uri").is_some_and(|u| u.eq_ignore_ascii_case(uri)))
            .cloned()
    };
    let newer = ext(COND_EXT);
    let newer_valids = ext(VALID_EXT);
    let valids = found.iter().find(|e| e.local() == "dataValidations");
    let valids = Validations::from_xml(valids, newer_valids.as_ref());
    let filter = found
        .iter()
        .filter(|e| e.local() == "autoFilter")
        .find_map(AutoFilter::from_xml);
    found.retain(|e| e.local() == "conditionalFormatting");
    Ok(SheetRules {
        filter,
        conds: CondFormats::from_xml(&found, newer.as_ref()),
        valids,
        defaults,
        page,
        view,
    })
}

/// The sizes `<sheetFormatPr>`, before the rows, gives those without their
/// own, and the digits of a column (8) if it gives no width.
fn default_sizes(head: &[u8]) -> Result<(Option<f64>, Option<f64>, f64), String> {
    let (mut height, mut width, mut base) = (None, None, 8.0);
    let mut tokens = Tokens::new(head);
    while let Some(tok) = tokens.next()? {
        match tok {
            Tok::Start(b"sheetFormatPr", a) | Tok::Empty(b"sheetFormatPr", a) => {
                for (key, value) in attrs(a) {
                    if !matches!(
                        key,
                        b"defaultRowHeight" | b"defaultColWidth" | b"baseColWidth"
                    ) {
                        continue;
                    }
                    if let Ok(v) = attr_value(value)?.parse::<f64>()
                        && v.is_finite()
                        && v > 0.0
                    {
                        match key {
                            b"defaultRowHeight" => height = Some(v),
                            b"defaultColWidth" => width = Some(v),
                            _ => base = v.min(255.0),
                        }
                    }
                }
                break;
            }
            Tok::Start(b"cols" | b"sheetData", _) | Tok::Empty(b"sheetData", _) => break,
            _ => {}
        }
    }
    Ok((height, width, base))
}

/// The same from a whole package, for a workbook IronCalc's importer read.
pub(crate) fn rules_of<R: Read + Seek>(file: R) -> Result<Vec<SheetRules>, String> {
    let mut zip = ZipArchive::new(file).map_err(zip_err)?;
    let paths = worksheet_paths(&mut zip)?;
    paths
        .iter()
        .map(|p| {
            let head = read_part(&mut zip, p)?.unwrap_or_default();
            take_rules(&mut Split {
                head,
                tail: Vec::new(),
            })
        })
        .collect()
}

fn zip_err(e: zip::result::ZipError) -> String {
    e.to_string()
}

fn read_part<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    path: &str,
) -> Result<Option<Vec<u8>>, String> {
    let mut file = match zip.by_name(path) {
        Ok(f) => f,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(zip_err(e)),
    };
    let mut bytes = Vec::with_capacity(usize::try_from(file.size()).unwrap_or(0));
    file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    Ok(Some(bytes))
}

/// The worksheet parts in the order IronCalc loads them (the workbook's
/// sheets whose relationship is a worksheet), resolved as IronCalc does.
fn worksheet_paths<R: Read + Seek>(zip: &mut ZipArchive<R>) -> Result<Vec<String>, String> {
    let workbook = read_part(zip, "xl/workbook.xml")?.ok_or("the file has no xl/workbook.xml")?;
    let rels = read_part(zip, "xl/_rels/workbook.xml.rels")?
        .ok_or("the file has no xl/_rels/workbook.xml.rels")?;
    let mut targets: HashMap<String, (String, String)> = HashMap::new();
    let mut tokens = Tokens::new(&rels);
    while let Some(tok) = tokens.next()? {
        if let Tok::Start(b"Relationship", a) | Tok::Empty(b"Relationship", a) = tok {
            let (mut id, mut kind, mut target) = (String::new(), String::new(), String::new());
            for (key, value) in attrs(a) {
                let value = attr_value(value)?.into_owned();
                match key {
                    b"Id" => id = value,
                    b"Type" => kind = value,
                    b"Target" => target = value,
                    _ => {}
                }
            }
            targets.insert(id, (kind, target));
        }
    }
    let mut paths = Vec::new();
    let mut tokens = Tokens::new(&workbook);
    while let Some(tok) = tokens.next()? {
        if let Tok::Start(b"sheet", a) | Tok::Empty(b"sheet", a) = tok {
            let Some((_, id)) = attrs(a).find(|(k, _)| k.ends_with(b":id")) else {
                return Err("a sheet without a relationship id".to_owned());
            };
            let id = attr_value(id)?;
            let (kind, target) = targets
                .get(id.as_ref())
                .ok_or_else(|| format!("the sheet's relationship {id} is missing"))?;
            if kind.ends_with("worksheet") {
                paths.push(match target.strip_prefix('/') {
                    Some(p) => p.to_owned(),
                    None => format!("xl/{target}"),
                });
            }
        }
    }
    Ok(paths)
}

/// A copy of the package for IronCalc's importer: its XML parts, with each
/// worksheet replaced by `sheets[path]` and without the shared strings
/// (read here, much faster).
fn skeleton<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    sheets: &HashMap<String, Vec<u8>>,
) -> Result<Vec<u8>, String> {
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for i in 0..zip.len() {
        let file = zip.by_index_raw(i).map_err(zip_err)?;
        let name = file.name().map_err(zip_err)?.into_owned();
        if let Some(xml) = sheets.get(&name) {
            drop(file);
            out.start_file(name, stored).map_err(zip_err)?;
            out.write_all(xml).map_err(|e| e.to_string())?;
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if file.is_dir()
            || name == "xl/sharedStrings.xml"
            || !(lower.ends_with(".xml") || lower.ends_with(".rels"))
        {
            continue;
        }
        out.raw_copy_file(file).map_err(zip_err)?;
    }
    Ok(out.finish().map_err(zip_err)?.into_inner())
}

/// Gives a workbook IronCalc read the names it cut short.
pub(crate) fn restore_names<R: Read + Seek>(
    workbook: &mut Workbook,
    file: R,
) -> Result<(), String> {
    let mut zip = ZipArchive::new(file).map_err(zip_err)?;
    let xml = read_part(&mut zip, "xl/workbook.xml")?.unwrap_or_default();
    super::names::restore_lists(workbook, &xml)
}

fn import(skeleton: &[u8], name: &str) -> Result<Workbook, String> {
    use ironcalc::error::XlsxError;
    ironcalc::import::load_from_xlsx_bytes(skeleton, name, "en", "UTC").map_err(|err| match err {
        XlsxError::Zip(why) => {
            format!("The file isn't an Excel workbook (.xlsx), or it is damaged. ({why})")
        }
        XlsxError::Xml(why) => format!("The workbook's contents couldn't be read: {why}"),
        XlsxError::NotImplemented(what) => {
            format!(
                "The workbook uses something {} can't open yet: {what}",
                crate::APP_NAME
            )
        }
        other => other.to_string(),
    })
}

/// What the workers need to parse formulas.
struct ParserInputs {
    names: Vec<String>,
    defined: Vec<DefinedNameS>,
    tables: HashMap<String, Table>,
}

/// One sheet's XML without its rows: up to and including `<sheetData>`,
/// and from `</sheetData>` on.
#[derive(Default)]
struct Split {
    head: Vec<u8>,
    tail: Vec<u8>,
}

/// Where `<sheetData` (with any prefix) starts in `text`: (where its `<`
/// is, the prefix with its colon).
fn find_sheet_data(text: &[u8]) -> Option<(usize, Vec<u8>)> {
    for at in memmem::find_iter(text, b"sheetData") {
        let after = text.get(at + 9).copied();
        if !matches!(after, Some(b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/')) {
            continue;
        }
        let mut lt = at;
        while lt > 0 {
            let b = text[lt - 1];
            if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':') {
                lt -= 1;
            } else {
                break;
            }
        }
        if lt == 0 || text[lt - 1] != b'<' {
            continue;
        }
        return Some((lt - 1, text[lt..at].to_vec()));
    }
    None
}

struct Job {
    seq: u64,
    sheet: usize,
    xml: Vec<u8>,
}

/// Reads `file`, an .xlsx file. `progress` hears the share read so far.
pub fn read<R: Read + Seek>(
    file: R,
    name: &str,
    keep_texts: bool,
    progress: &mut dyn FnMut(f64),
) -> Result<ReadWorkbook, String> {
    let mut zip = ZipArchive::new(file).map_err(|e| {
        format!("The file isn't an Excel workbook (.xlsx), or it is damaged. ({e})")
    })?;
    let paths = worksheet_paths(&mut zip)?;
    let styles = crate::formats::read_styles(&mut zip);
    let strings = match read_part(&mut zip, "xl/sharedStrings.xml")? {
        Some(xml) => read_shared_strings(&xml)?,
        None => Vec::new(),
    };

    // What formulas need: the sheets' names, defined names and tables.
    let minimal = b"<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData/></worksheet>";
    let empty_sheets: HashMap<String, Vec<u8>> = paths
        .iter()
        .map(|p| (p.clone(), minimal.to_vec()))
        .collect();
    let first = import(&skeleton(&mut zip, &empty_sheets)?, name)?;
    if first.worksheets.len() != paths.len() {
        return Err("the workbook's sheets couldn't be matched to its parts".to_owned());
    }
    let inputs = Arc::new(ParserInputs {
        names: first.worksheets.iter().map(|w| w.name.clone()).collect(),
        defined: first.get_defined_names_with_scope(),
        tables: first.tables.clone(),
    });
    drop(first);

    let total: u64 = paths
        .iter()
        .filter_map(|p| zip.by_name(p).ok().map(|f| f.size()))
        .sum::<u64>()
        .max(1);
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
    let failed = AtomicBool::new(false);
    // Few blocks wait: each is 1 MB of XML (and more once read).
    let (job_tx, job_rx) = sync_channel::<Job>(2);
    let job_rx = Mutex::new(job_rx);
    let (out_tx, out_rx) = sync_channel::<(u64, usize, Result<Block, String>)>(workers);
    let sheet_count = paths.len();

    let (splits, assembled) = std::thread::scope(|scope| {
        let assembler = scope.spawn(|| assemble(out_rx, sheet_count, strings, &failed));
        for _ in 0..workers {
            let out_tx = out_tx.clone();
            let job_rx = &job_rx;
            let inputs = inputs.clone();
            let failed = &failed;
            scope.spawn(move || {
                let mut contexts: HashMap<usize, SheetContext> = HashMap::new();
                loop {
                    let job = match job_rx.lock() {
                        Ok(rx) => rx.recv(),
                        Err(_) => break,
                    };
                    let Ok(job) = job else { break };
                    if failed.load(Ordering::Relaxed) {
                        continue;
                    }
                    let ctx = contexts.entry(job.sheet).or_insert_with(|| SheetContext {
                        name: inputs.names.get(job.sheet).cloned().unwrap_or_default(),
                        parser: new_parser_english(
                            inputs.names.clone(),
                            inputs.defined.clone(),
                            inputs.tables.clone(),
                        ),
                        keep_texts,
                    });
                    let block = read_block(&job.xml, ctx);
                    drop(job.xml);
                    if out_tx.send((job.seq, job.sheet, block)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(out_tx);
        let splits = split_sheets(&mut zip, &paths, &job_tx, &failed, total, progress);
        drop(job_tx);
        let assembled = assembler
            .join()
            .unwrap_or_else(|_| Err("reading the cells failed".to_owned()));
        (splits, assembled)
    });
    let mut splits = splits?;
    let rules = splits
        .iter_mut()
        .map(take_rules)
        .collect::<Result<Vec<_>, _>>()?;
    let (builds, strings) = assembled?;

    // Everything but the cells, read by IronCalc.
    let sheets: HashMap<String, Vec<u8>> = paths
        .iter()
        .zip(splits)
        .map(|(p, s)| {
            let mut xml = s.head;
            xml.extend_from_slice(&s.tail);
            (p.clone(), xml)
        })
        .collect();
    let mut workbook = import(&skeleton(&mut zip, &sheets)?, name)?;
    drop(sheets);
    let part = read_part(&mut zip, "xl/workbook.xml")?.unwrap_or_default();
    super::names::restore_lists(&mut workbook, &part)?;
    if workbook.worksheets.len() != builds.len() {
        return Err("the workbook's sheets couldn't be matched to its parts".to_owned());
    }
    let mut formulas = Vec::with_capacity(builds.len());
    for (worksheet, build) in workbook.worksheets.iter_mut().zip(builds) {
        worksheet.sheet_data = build.sheet_data;
        worksheet.rows = build.rows;
        worksheet.shared_formulas = build.shared_formulas;
        formulas.push(build.formulas);
        // Cells a merged range covers hold no content (IronCalc's rule).
        for merged in &worksheet.merged_cells {
            for row in merged.row..=merged.last_row() {
                for column in merged.column..=merged.last_column() {
                    if (row, column) == (merged.row, merged.column) {
                        continue;
                    }
                    if let Some(cell) = worksheet.sheet_data.cell_mut(row, column) {
                        *cell = Cell::EmptyCell {
                            s: cell.get_style(),
                        };
                    }
                }
            }
        }
    }
    workbook.shared_strings = strings.into_strings();
    progress(1.0);
    Ok(ReadWorkbook {
        workbook,
        formulas,
        styles,
        rules,
    })
}

/// Takes the blocks in order and builds the sheets.
fn assemble(
    results: Receiver<(u64, usize, Result<Block, String>)>,
    sheets: usize,
    strings: Vec<String>,
    failed: &AtomicBool,
) -> Result<(Vec<SheetBuild>, StringTable), String> {
    let mut builds: Vec<SheetBuild> = (0..sheets).map(|_| SheetBuild::default()).collect();
    let mut strings = StringTable::new(strings);
    let mut waiting: std::collections::BTreeMap<u64, (usize, Result<Block, String>)> =
        std::collections::BTreeMap::new();
    let mut next = 0u64;
    let mut error = None;
    for (seq, sheet, block) in results {
        waiting.insert(seq, (sheet, block));
        while let Some((sheet, block)) = waiting.remove(&next) {
            next += 1;
            match block {
                Ok(block) if error.is_none() => {
                    if let Some(build) = builds.get_mut(sheet) {
                        build.add(block, &mut strings);
                    }
                }
                Ok(_) => {}
                Err(why) => {
                    failed.store(true, Ordering::Relaxed);
                    error.get_or_insert(why);
                }
            }
        }
    }
    match error {
        Some(why) => Err(format!("The workbook's contents couldn't be read: {why}")),
        None if !waiting.is_empty() => Err("some of the cells couldn't be read".to_owned()),
        None => Ok((builds, strings)),
    }
}

/// Reads each sheet part, keeps its XML around the rows, and sends the
/// rows to the workers in blocks.
fn split_sheets<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    paths: &[String],
    jobs: &std::sync::mpsc::SyncSender<Job>,
    failed: &AtomicBool,
    total: u64,
    progress: &mut dyn FnMut(f64),
) -> Result<Vec<Split>, String> {
    let mut splits = Vec::with_capacity(paths.len());
    let mut seq = 0u64;
    let mut done = 0u64;
    for (sheet, path) in paths.iter().enumerate() {
        let mut file = zip.by_name(path).map_err(zip_err)?;
        let mut split = Split::default();
        let mut buf: Vec<u8> = Vec::with_capacity(BLOCK + CHUNK);
        let mut eof = false;
        let mut fill = |buf: &mut Vec<u8>, eof: &mut bool| -> Result<(), String> {
            let start = buf.len();
            buf.resize(start + CHUNK, 0);
            let n = file.read(&mut buf[start..]).map_err(|e| e.to_string())?;
            buf.truncate(start + n);
            if n == 0 {
                *eof = true;
            }
            done += n as u64;
            progress(done as f64 / total as f64);
            Ok(())
        };
        // Up to the start of the rows.
        let rows_start = loop {
            if let Some((lt, prefix)) = find_sheet_data(&buf)
                && let Some(gt) = memchr::memchr(b'>', &buf[lt..])
            {
                let end = lt + gt + 1;
                let empty = buf[lt + gt - 1] == b'/';
                break Some((end, prefix, empty));
            }
            if eof {
                break None;
            }
            fill(&mut buf, &mut eof)?;
        };
        let Some((rows_from, prefix, empty)) = rows_start else {
            // No rows at all.
            split.head = buf;
            splits.push(split);
            continue;
        };
        split.head = buf[..rows_from].to_vec();
        buf.drain(..rows_from);
        if empty {
            while !eof {
                fill(&mut buf, &mut eof)?;
            }
            split.tail = buf;
            splits.push(split);
            continue;
        }
        let close = [b"</".as_slice(), &prefix, b"sheetData"].concat();
        let row_tag = [b"<".as_slice(), &prefix, b"row"].concat();
        let mut scanned = 0usize;
        loop {
            if failed.load(Ordering::Relaxed) {
                return Err("stopped".to_owned());
            }
            let from = scanned.saturating_sub(close.len());
            if let Some(at) = memmem::find(&buf[from..], &close).map(|i| from + i) {
                if at > 0 {
                    send(jobs, &mut seq, sheet, buf[..at].to_vec())?;
                }
                buf.drain(..at);
                while !eof {
                    fill(&mut buf, &mut eof)?;
                }
                split.tail = buf;
                break;
            }
            scanned = buf.len();
            if buf.len() >= BLOCK {
                // Up to the last row that starts in the buffer.
                let cut = memmem::rfind_iter(&buf[1..], &row_tag)
                    .map(|i| i + 1)
                    .find(|&i| {
                        matches!(
                            buf.get(i + row_tag.len()),
                            Some(b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/')
                        )
                    });
                if let Some(cut) = cut {
                    send(jobs, &mut seq, sheet, buf[..cut].to_vec())?;
                    buf.drain(..cut);
                    scanned = buf.len();
                }
            }
            if eof {
                return Err(format!("{path} ends inside its cells"));
            }
            fill(&mut buf, &mut eof)?;
        }
        splits.push(split);
    }
    Ok(splits)
}

fn send(
    jobs: &std::sync::mpsc::SyncSender<Job>,
    seq: &mut u64,
    sheet: usize,
    xml: Vec<u8>,
) -> Result<(), String> {
    jobs.send(Job {
        seq: *seq,
        sheet,
        xml,
    })
    .map_err(|_| "the cell readers stopped".to_owned())?;
    *seq += 1;
    Ok(())
}
