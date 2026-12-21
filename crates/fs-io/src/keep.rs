//! What IronCalc drops from an .xlsx file, kept aside when it is opened and
//! put back when it is saved.
//!
//! IronCalc's exporter writes each sheet's cells, sizes, frozen panes,
//! merged cells, conditional formats, data validation and hyperlinks, and
//! nothing else.
//! [`Kept::read`] takes from the original file each sheet's other elements
//! (drawings with their images and charts, comments, data validation,
//! AutoFilter, print setup, tables, protection, tab color, sparklines, …)
//! with the parts they point at, and [`Kept::merge_into`] puts them into
//! what IronCalc wrote, in the order the file format wants. What can't be
//! kept this way (PivotTables, macros, links to other workbooks, outlines,
//! text with mixed formatting inside a cell) is listed in [`Kept::lost`] so
//! the app can warn before saving. Cell formats aren't IronCalc's to keep:
//! fs-calc writes styles.xml and the theme itself.
//!
//! The kept elements are positional (cell ranges): saving moves them as the
//! rows, columns and sheets moved since the file was opened
//! ([Kept::adjusted], `shift.rs`). What lies over the cells (pictures,
//! charts, shapes) goes to the engine, and its drawing parts are written
//! again when it changed (`drawing.rs`).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use fs_calc::chart::{Chart, ChartTheme, Points};
use fs_calc::drawing::{Drawn, Media, NewImage};
use fs_calc::{
    Body, Drawings, Engine, IronCalcEngine, Package, RawPart, SheetChange, Sizes, ZipOut,
};
use quick_xml::Reader;
use quick_xml::events::Event;
use zip::ZipArchive;

use crate::chart;
use crate::drawing::{self, AsOpened};
use crate::shift;
use crate::source::{Found, Held, Source};
use crate::xml::{self, ContentTypes, MC_NS, REL_NS, Rel};

/// The children of a worksheet in the order the file format requires
/// (ECMA-376 `CT_Worksheet`).
const SHEET_ORDER: [&str; 39] = [
    "sheetPr",
    "dimension",
    "sheetViews",
    "sheetFormatPr",
    "cols",
    "sheetData",
    "sheetCalcPr",
    "sheetProtection",
    "protectedRanges",
    "scenarios",
    "autoFilter",
    "sortState",
    "dataConsolidate",
    "customSheetViews",
    "mergeCells",
    "phoneticPr",
    "conditionalFormatting",
    "dataValidations",
    "hyperlinks",
    "printOptions",
    "pageMargins",
    "pageSetup",
    "headerFooter",
    "rowBreaks",
    "colBreaks",
    "customProperties",
    "cellWatches",
    "ignoredErrors",
    "smartTags",
    "drawing",
    "legacyDrawing",
    "legacyDrawingHF",
    "drawingHF",
    "picture",
    "oleObjects",
    "controls",
    "webPublishItems",
    "tableParts",
    "extLst",
];

/// The sheet children the engine writes itself.
const WRITTEN_BY_ENGINE: [&str; 16] = [
    "dimension",
    "sheetViews",
    "cols",
    "sheetData",
    "autoFilter",
    "mergeCells",
    "conditionalFormatting",
    "dataValidations",
    "hyperlinks",
    "printOptions",
    "pageMargins",
    "pageSetup",
    "headerFooter",
    "rowBreaks",
    "colBreaks",
    "extLst",
];

/// The `extLst` entries the engine writes: the newer conditional formats
/// and validations.
const ENGINE_EXTS: [&str; 2] = [
    "{78C0D931-6437-407d-A8EE-F0AAD7539E65}",
    "{CCE6A557-97BC-4b89-ADB6-D9C93CAAB3DF}",
];
/// Slicer lists, which need the workbook's slicer caches (not kept).
const SLICER_EXTS: [&str; 2] = [
    "{A8765BA9-456A-4dab-B4F3-ACF838C121DE}",
    "{3A4CF648-6AED-40f4-86FF-DC5316D8AED3}",
];

/// What the user is told can't be saved, by feature (Excel's names).
const PIVOT_TABLES: &str = "PivotTables";
const SLICERS: &str = "Slicers and timelines";
const OUTLINES: &str = "Grouped rows or columns (outlines)";
fn unreadable() -> String {
    format!("Parts of the file {} couldn't read", crate::APP_NAME)
}
const OBJECTS: &str = "Some embedded objects";

const DRAWING_TYPE: &str = "application/vnd.openxmlformats-officedocument.drawing+xml";
const DRAWING_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing";

/// The place of `<drawing>` in [`SHEET_ORDER`].
fn drawing_order() -> usize {
    let place = SHEET_ORDER.iter().position(|n| *n == "drawing");
    place.unwrap_or(SHEET_ORDER.len())
}

/// One sheet's kept elements.
#[derive(Debug, Clone, Default)]
struct KeptSheet {
    /// The folder of the original sheet part.
    source_dir: String,
    /// The new id of the printer's own settings, which `<pageSetup>` names.
    printer: Option<String>,
    /// (place in [`SHEET_ORDER`], XML) with relationship ids renamed.
    fragments: Vec<(usize, String)>,
    /// `<ext>` entries for the sheet's `extLst`.
    exts: Vec<String>,
    /// Namespace declarations the fragments need (prefix → URI).
    namespaces: BTreeMap<String, String>,
    /// Prefixes the original marked `mc:Ignorable` that the fragments use.
    ignorable: BTreeSet<String>,
    /// The sheet's relationships the fragments use (renamed ids).
    rels: Vec<Rel>,
}

impl KeptSheet {
    /// The relationship of its drawing.
    fn drawing(&self) -> Option<&Rel> {
        let (_, tag) = self.fragments.iter().find(|f| f.0 == drawing_order())?;
        let used = drawing::used_ids(tag).ok()?;
        self.rels.iter().find(|r| used.contains(&r.id))
    }

    fn drop_drawing(&mut self) {
        let id = self.drawing().map(|r| r.id.clone());
        self.rels.retain(|r| Some(&r.id) != id.as_ref());
        self.fragments.retain(|f| f.0 != drawing_order());
    }

    /// Part `path` is its drawing: it had none.
    fn add_drawing(&mut self, path: &str) {
        let taken = |id: &String| self.rels.iter().any(|r| r.id == *id);
        let mut ids = (1..).map(|n| format!("fs{n}"));
        let id = ids.find(|id| !taken(id)).unwrap_or_default();
        self.fragments.push((
            drawing_order(),
            format!("<drawing xmlns:r=\"{REL_NS}\" r:id=\"{id}\"/>"),
        ));
        self.rels.push(Rel {
            id,
            rel_type: DRAWING_REL.to_owned(),
            target: format!("/{}", encode_target(path)),
            external: false,
        });
    }
}

/// Where a part's bytes are.
#[derive(Debug, Clone)]
enum Bytes {
    /// In the original file, copied from it when saving.
    InFile,
    Here(Arc<[u8]>),
    /// An image inserted since the file was opened.
    Image(Arc<NewImage>),
}

impl Bytes {
    fn held(&self) -> Option<&[u8]> {
        match self {
            Bytes::InFile => None,
            Bytes::Here(bytes) => Some(bytes),
            Bytes::Image(image) => Some(&image.bytes),
        }
    }
}

/// A part copied as it was (a drawing, an image, a chart, its `.rels`).
#[derive(Debug, Clone)]
struct KeptPart {
    bytes: Bytes,
    /// `None` for `.rels` parts, which have a default type.
    content_type: Option<String>,
}

/// What [`Kept::read`] took from an .xlsx file.
#[derive(Debug, Clone, Default)]
pub struct Kept {
    /// By `sheetId`.
    sheets: BTreeMap<u32, KeptSheet>,
    /// Workbook relationships to put back (the people of threaded
    /// comments), renamed.
    workbook_rels: Vec<Rel>,
    /// The new ids of the workbook relationships to linked workbooks, in
    /// the order `<externalReferences>` lists them.
    external_refs: Vec<String>,
    /// By path in the package.
    parts: BTreeMap<String, KeptPart>,
    /// By part path: the sheets (their `sheetId`) whose elements lead to it;
    /// 0 for the workbook's.
    owners: BTreeMap<String, BTreeSet<u32>>,
    /// By part path: the parts it points at.
    leads_to: BTreeMap<String, Vec<String>>,
    /// By `sheetId`: what the sheet's drawing part held, until the engine
    /// has it, and then what the engine was given.
    raws: BTreeMap<u32, (Arc<str>, Vec<drawing::Raw>)>,
    drawings: BTreeMap<u32, AsOpened>,
    /// The features of the file that saving loses, in Excel's words, each
    /// once.
    pub lost: Vec<String>,
    /// The sheet that was showing when the file was saved, counted among
    /// the worksheets (what the engine loads).
    pub active_sheet: u32,
    /// The file asks to be recalculated when opened (`fullCalcOnLoad`,
    /// set by programs that write formulas without their values).
    pub recalc_on_load: bool,
}

/// A sheet listed in `workbook.xml`.
struct SheetEntry {
    sheet_id: u32,
    rel_id: String,
}

/// What `workbook.xml` says.
#[derive(Default)]
struct WorkbookInfo {
    sheets: Vec<SheetEntry>,
    active_tab: usize,
    date1904: bool,
    protected: bool,
    full_calc_on_load: bool,
    /// The relationship ids of `<externalReference>`s, in order: formulas
    /// name the linked workbooks by that order (`[1]Sheet1!A1`).
    external_refs: Vec<String>,
}

fn read_workbook(text: &str) -> Result<WorkbookInfo, String> {
    let mut reader = Reader::from_str(text);
    let mut info = WorkbookInfo::default();
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(tag) | Event::Empty(tag) => {
                let a = xml::attrs(&tag);
                match xml::local(tag.name().0) {
                    "sheet" => {
                        let rel_id = a
                            .iter()
                            .find(|(k, _)| k.ends_with(":id"))
                            .map(|(_, v)| v.clone())
                            .unwrap_or_default();
                        let sheet_id = xml::attr(&a, "sheetId")
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(0);
                        info.sheets.push(SheetEntry { sheet_id, rel_id });
                    }
                    "workbookView" => {
                        if let Some(tab) = xml::attr(&a, "activeTab").and_then(|t| t.parse().ok()) {
                            info.active_tab = tab;
                        }
                    }
                    "workbookPr" => {
                        info.date1904 = matches!(xml::attr(&a, "date1904"), Some("1" | "true"));
                    }
                    "workbookProtection" => info.protected = true,
                    "externalReference" => {
                        if let Some((_, id)) = a.iter().find(|(k, _)| k.ends_with(":id")) {
                            info.external_refs.push(id.clone());
                        }
                    }
                    "calcPr" => {
                        info.full_calc_on_load =
                            matches!(xml::attr(&a, "fullCalcOnLoad"), Some("1" | "true"));
                    }
                    _ => {}
                }
            }
            Event::Eof => return Ok(info),
            _ => {}
        }
    }
}

/// Reads part `path` as text (UTF-8, a byte-order mark dropped).
fn read_text<R: Read + std::io::Seek>(zip: &mut ZipArchive<R>, path: &str) -> Option<String> {
    let bytes = read_bytes(zip, path)?;
    let text = String::from_utf8(bytes).ok()?;
    Some(text.trim_start_matches('\u{feff}').to_owned())
}

/// Read from a big part this much at a time.
const CHUNK: usize = 1 << 20;

/// Sheet `path`'s XML with the rows left out (an empty `<sheetData>`), and
/// whether any row is in an outline. Read a piece at a time: the rows are
/// nearly all of a big sheet, which needn't be in memory at once.
fn sheet_without_rows<R: Read + std::io::Seek>(
    zip: &mut ZipArchive<R>,
    path: &str,
) -> Option<(String, bool)> {
    const OUTLINE: &[u8] = b"outlineLevel=";
    let mut file = zip.by_name(path).ok()?;
    let mut chunk = vec![0u8; CHUNK];
    // Adds the next piece to `buf`; false at the end.
    let mut more = |buf: &mut Vec<u8>| -> Option<bool> {
        let n = file.read(&mut chunk).ok()?;
        buf.extend_from_slice(&chunk[..n]);
        Some(n > 0)
    };
    let mut buf = Vec::new();
    // Up to the end of the `<sheetData …>` tag.
    let (head_end, close) = loop {
        if let Some((lt, prefix)) = find_sheet_data(&buf)
            && let Some(gt) = memchr::memchr(b'>', &buf[lt..])
        {
            let gt = lt + gt;
            if buf[gt - 1] == b'/' {
                // No rows.
                while more(&mut buf)? {}
                return Some((utf8_text(buf)?, false));
            }
            break (gt + 1, [b"</".as_slice(), &prefix, b"sheetData"].concat());
        }
        if !more(&mut buf)? {
            // No `<sheetData>` at all.
            return Some((utf8_text(buf)?, false));
        }
    };
    let mut rows = buf.split_off(head_end);
    let mut head = buf;
    // The rows, until `</sheetData`; only a short overlap stays between
    // pieces, for a name split across them.
    let keep = close.len().max(OUTLINE.len()) - 1;
    let mut outline = false;
    let tail = loop {
        let found = memchr::memmem::find(&rows, &close);
        let rows_end = found.unwrap_or(rows.len());
        outline = outline || memchr::memmem::find(&rows[..rows_end], OUTLINE).is_some();
        if let Some(at) = found {
            let mut tail = rows.split_off(at);
            while more(&mut tail)? {}
            break tail;
        }
        let drop_to = rows.len().saturating_sub(keep);
        rows.drain(..drop_to);
        if !more(&mut rows)? {
            // The rows never end: the file is damaged.
            return None;
        }
    };
    head.extend_from_slice(&tail);
    Some((utf8_text(head)?, outline))
}

/// Where `<sheetData` (with any prefix) starts in `text`: (where its `<`
/// is, the prefix with its colon).
fn find_sheet_data(text: &[u8]) -> Option<(usize, Vec<u8>)> {
    for at in memchr::memmem::find_iter(text, b"sheetData") {
        if !matches!(
            text.get(at + 9),
            Some(b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/')
        ) {
            continue;
        }
        let mut lt = at;
        while lt > 0 && (text[lt - 1].is_ascii_alphanumeric() || b"_-.:".contains(&text[lt - 1])) {
            lt -= 1;
        }
        if lt > 0 && text[lt - 1] == b'<' {
            return Some((lt - 1, text[lt..at].to_vec()));
        }
    }
    None
}

/// Whether part `path` holds any of `needles`, read a piece at a time.
fn part_contains<R: Read + std::io::Seek>(
    zip: &mut ZipArchive<R>,
    path: &str,
    needles: &[&[u8]],
) -> bool {
    let Ok(mut file) = zip.by_name(path) else {
        return false;
    };
    let keep = needles.iter().map(|n| n.len()).max().unwrap_or(1) - 1;
    let mut buf = Vec::with_capacity(CHUNK + keep);
    let mut chunk = vec![0u8; CHUNK];
    loop {
        let Ok(n) = file.read(&mut chunk) else {
            return false;
        };
        buf.extend_from_slice(&chunk[..n]);
        if needles
            .iter()
            .any(|needle| memchr::memmem::find(&buf, needle).is_some())
        {
            return true;
        }
        if n == 0 {
            return false;
        }
        buf.drain(..buf.len().saturating_sub(keep));
    }
}

fn utf8_text(bytes: Vec<u8>) -> Option<String> {
    let text = String::from_utf8(bytes).ok()?;
    Some(match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_owned(),
        None => text,
    })
}

fn read_bytes<R: Read + std::io::Seek>(zip: &mut ZipArchive<R>, path: &str) -> Option<Vec<u8>> {
    let mut file = zip.by_name(path).ok()?;
    let mut bytes = Vec::with_capacity(usize::try_from(file.size()).unwrap_or(0));
    file.read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Parts IronCalc writes itself: what we keep must not land on them.
fn written_by_engine(path: &str) -> bool {
    const FIXED: [&str; 10] = [
        "[Content_Types].xml",
        "_rels/.rels",
        "docProps/app.xml",
        "docProps/core.xml",
        "xl/workbook.xml",
        "xl/_rels/workbook.xml.rels",
        "xl/styles.xml",
        "xl/sharedStrings.xml",
        "xl/metadata.xml",
        "xl/theme/theme1.xml",
    ];
    FIXED.contains(&path)
        || path.starts_with("xl/worksheets/sheet")
        || path.starts_with("xl/worksheets/_rels/sheet")
}

impl Kept {
    /// Nothing to put back and nothing lost.
    pub fn is_empty(&self) -> bool {
        !self.has_parts() && self.lost.is_empty()
    }

    /// Whether saving puts anything back.
    fn has_parts(&self) -> bool {
        !self.sheets.is_empty() || !self.workbook_rels.is_empty()
    }

    /// How many links to other workbooks the file keeps.
    pub fn external_links(&self) -> usize {
        self.external_refs.len()
    }

    fn lose(&mut self, what: impl Into<String>) {
        let what = what.into();
        if !self.lost.contains(&what) {
            self.lost.push(what);
        }
    }

    /// Takes what IronCalc drops from the .xlsx file `bytes`. Never fails:
    /// what it can't read is listed in [`Kept::lost`]. `parts_in_file`:
    /// the file stays open (a [`crate::Source`]) and saving copies the
    /// kept parts from it; otherwise they are held here.
    pub fn read(bytes: &[u8], parts_in_file: bool) -> Kept {
        Kept::read_from(Cursor::new(bytes), parts_in_file)
    }

    /// [`Kept::read`] from `file`, read a part at a time.
    pub fn read_from<R: Read + std::io::Seek>(file: R, parts_in_file: bool) -> Kept {
        let mut kept = Kept::default();
        let mut zip = match ZipArchive::new(file) {
            Ok(zip) => zip,
            Err(err) => {
                log::warn!("not a zip file: {err}");
                kept.lose(unreadable());
                return kept;
            }
        };
        if let Err(err) = kept.read_package(&mut zip, parts_in_file) {
            log::warn!("could not read the package: {err}");
            kept.lose(unreadable());
        }
        kept
    }

    fn read_package<R: Read + std::io::Seek>(
        &mut self,
        zip: &mut ZipArchive<R>,
        parts_in_file: bool,
    ) -> Result<(), String> {
        let types = ContentTypes::parse(
            &read_text(zip, "[Content_Types].xml").ok_or("no [Content_Types].xml")?,
        )?;
        let package_rels = xml::rels(&read_text(zip, "_rels/.rels").ok_or("no _rels/.rels")?)?;
        let mut workbook_path = "xl/workbook.xml".to_owned();
        for rel in &package_rels {
            match rel.kind() {
                "officeDocument" => {
                    if let Some(path) = xml::resolve("", &rel.target) {
                        workbook_path = path;
                    }
                }
                "custom-properties" => self.lose("Custom document properties"),
                _ => {}
            }
        }
        let workbook_dir = xml::folder(&workbook_path).to_owned();
        let info = read_workbook(&read_text(zip, &workbook_path).ok_or("no workbook part")?)?;
        self.recalc_on_load = info.full_calc_on_load;
        if info.date1904 {
            self.lose("The 1904 date system (dates would shift by four years)");
        }
        if info.protected {
            self.lose("Workbook structure protection");
        }
        let workbook_rels = match read_text(zip, &xml::rels_path(&workbook_path)) {
            Some(text) => xml::rels(&text)?,
            None => Vec::new(),
        };
        let mut queue: VecDeque<String> = VecDeque::new();
        let mut external_ids: HashMap<String, String> = HashMap::new();
        for rel in &workbook_rels {
            match rel.kind() {
                "worksheet" | "styles" | "sharedStrings" | "theme" | "calcChain"
                | "sheetMetadata" => {}
                // Links to other workbooks (with their cached values) and
                // the people of threaded comments: kept as they were.
                "person" | "externalLink" if !rel.external => {
                    let Some(path) = xml::resolve(&workbook_dir, &rel.target) else {
                        self.lose(unreadable());
                        continue;
                    };
                    queue.push_back(path.clone());
                    self.owners.entry(path.clone()).or_default().insert(0);
                    let id = format!("fsw{}", self.workbook_rels.len() + 1);
                    if rel.kind() == "externalLink" {
                        external_ids.insert(rel.id.clone(), id.clone());
                    }
                    self.workbook_rels.push(Rel {
                        id,
                        target: format!("/{}", encode_target(&path)),
                        ..rel.clone()
                    });
                }
                "externalLink" => self.lose("Links to other workbooks"),
                "pivotCacheDefinition" => self.lose(PIVOT_TABLES),
                "connections" => self.lose("Data connections and queries"),
                "vbaProject" => self.lose("Macros"),
                "slicerCache" | "timelineCache" => self.lose(SLICERS),
                "customXml" => self.lose("Custom XML data"),
                "chartsheet" => self.lose("Chart sheets"),
                "dialogsheet" | "macrosheet" | "xlMacrosheet" | "xlIntlMacrosheet" => {
                    self.lose("Macro and dialog sheets");
                }
                kind if kind.starts_with("rd") || kind.starts_with("richValue") => {
                    self.lose("Pictures in cells and data types");
                }
                kind => self.lose(format!("Other workbook parts ({kind})")),
            }
        }
        for old in &info.external_refs {
            match external_ids.get(old) {
                Some(new) => self.external_refs.push(new.clone()),
                // A formula's `[n]` would point at the wrong workbook.
                None => self.lose("Links to other workbooks"),
            }
        }
        // The sheets the engine loads: worksheets, in tab order.
        let mut worksheet_index = 0u32;
        for (tab, entry) in info.sheets.iter().enumerate() {
            let Some(rel) = workbook_rels.iter().find(|r| r.id == entry.rel_id) else {
                continue;
            };
            if rel.kind() != "worksheet" {
                continue;
            }
            if tab == info.active_tab {
                self.active_sheet = worksheet_index;
            }
            worksheet_index += 1;
            let Some(path) = xml::resolve(&workbook_dir, &rel.target) else {
                self.lose(unreadable());
                continue;
            };
            match self.read_sheet(zip, &path) {
                Ok(Some((mut sheet, targets))) => {
                    self.read_drawing(zip, entry.sheet_id, &mut sheet);
                    for target in &targets {
                        self.owners
                            .entry(target.clone())
                            .or_default()
                            .insert(entry.sheet_id);
                    }
                    queue.extend(targets);
                    self.sheets.insert(entry.sheet_id, sheet);
                }
                Ok(None) => {}
                Err(err) => {
                    log::warn!("could not read {path}: {err}");
                    self.lose(unreadable());
                }
            }
        }
        self.copy_parts(zip, &types, queue, parts_in_file);
        self.check_formatting(zip, &workbook_dir, &workbook_rels);
        Ok(())
    }

    /// What lies over the sheet's cells, for [`Kept::give_drawings`].
    fn read_drawing<R: Read + std::io::Seek>(
        &mut self,
        zip: &mut ZipArchive<R>,
        sheet_id: u32,
        sheet: &mut KeptSheet,
    ) {
        let part = sheet
            .drawing()
            .filter(|r| !r.external)
            .and_then(|r| xml::resolve(&sheet.source_dir, &r.target));
        let Some(path) = part else {
            return;
        };
        let raws = (|| -> Result<Vec<drawing::Raw>, String> {
            let text = read_text(zip, &path).ok_or("it is missing or isn't text")?;
            let rels = match read_text(zip, &xml::rels_path(&path)) {
                Some(rels) => xml::rels(&rels)?,
                None => Vec::new(),
            };
            let mut raws = drawing::parse(&text, &path, &rels)?;
            for chart in raws.iter_mut().filter_map(|r| r.chart.as_mut()) {
                chart.text = read_text(zip, &chart.path);
            }
            Ok(raws)
        })();
        match raws {
            Ok(raws) => {
                self.raws.insert(sheet_id, (path.into(), raws));
            }
            Err(why) => {
                log::warn!("could not read {path}: {why}");
                sheet.drop_drawing();
                self.lose(OBJECTS);
            }
        }
    }

    /// One sheet: its elements IronCalc drops and the parts they point at.
    /// `None` when there is nothing to keep.
    fn read_sheet<R: Read + std::io::Seek>(
        &mut self,
        zip: &mut ZipArchive<R>,
        path: &str,
    ) -> Result<Option<(KeptSheet, Vec<String>)>, String> {
        let (text, rows_outlined) =
            sheet_without_rows(zip, path).ok_or("missing, damaged or not UTF-8")?;
        if rows_outlined {
            self.lose(OUTLINES);
        }
        let top = xml::top(&text)?;
        let dir = xml::folder(path).to_owned();
        let rels = match read_text(zip, &xml::rels_path(path)) {
            Some(t) => xml::rels(&t)?,
            None => Vec::new(),
        };
        // Old id → new id for what we carry; ids of what we drop.
        let mut renamed: HashMap<String, String> = HashMap::new();
        let mut sheet = KeptSheet {
            source_dir: dir.clone(),
            ..KeptSheet::default()
        };
        let mut targets = Vec::new();
        for rel in &rels {
            match rel.kind() {
                // IronCalc writes hyperlinks itself.
                "hyperlink" => continue,
                "pivotTable" => {
                    self.lose(PIVOT_TABLES);
                    continue;
                }
                "slicer" | "timeline" => {
                    self.lose(SLICERS);
                    continue;
                }
                _ => {}
            }
            if !rel.external {
                match xml::resolve(&dir, &rel.target) {
                    Some(p) if !written_by_engine(&p) => targets.push(p),
                    _ => {
                        self.lose(OBJECTS);
                        continue;
                    }
                }
            }
            let id = format!("fs{}", sheet.rels.len() + 1);
            renamed.insert(rel.id.clone(), id.clone());
            sheet.rels.push(Rel { id, ..rel.clone() });
        }
        let r_prefixes = top.prefixes_of(REL_NS);
        let ignorable: BTreeSet<String> = top
            .prefixes_of(MC_NS)
            .iter()
            .filter_map(|mc| xml::attr(&top.root_attrs, &format!("{mc}:Ignorable")))
            .flat_map(|list| list.split_whitespace().map(str::to_owned))
            .collect();
        for child in &top.children {
            let span = &text[child.start..child.end];
            let name = xml::local(&child.name);
            let order_name = if name == "AlternateContent" {
                child.first_grandchild.as_deref().map_or("", xml::local)
            } else {
                name
            };
            if matches!(name, "sheetData" | "cols") && span.contains("outlineLevel=") {
                self.lose(OUTLINES);
            }
            if name == "extLst" {
                for ext in xml::top(span)?.children {
                    let ext_text = &span[ext.start..ext.end];
                    let uri = ext_uri(ext_text);
                    let ours = |e: &&str| e.eq_ignore_ascii_case(&uri);
                    if ENGINE_EXTS.iter().any(ours) || SLICER_EXTS.contains(&uri.as_str()) {
                        continue;
                    }
                    if let Some(fragment) = self.carry(
                        &top,
                        ext_text,
                        &r_prefixes,
                        &renamed,
                        &mut sheet,
                        &ignorable,
                    ) {
                        sheet.exts.push(fragment);
                    }
                }
                continue;
            }
            if name == "pageSetup" {
                let attrs = xml::top(span)?.root_attrs;
                sheet.printer = r_prefixes
                    .iter()
                    .find_map(|p| xml::attr(&attrs, &format!("{p}:id")))
                    .and_then(|id| renamed.get(id).cloned());
            }
            if WRITTEN_BY_ENGINE.contains(&name) {
                continue;
            }
            let Some(order) = SHEET_ORDER.iter().position(|n| *n == order_name) else {
                self.lose(format!("Other parts of the sheets ({name})"));
                continue;
            };
            if let Some(fragment) =
                self.carry(&top, span, &r_prefixes, &renamed, &mut sheet, &ignorable)
            {
                sheet.fragments.push((order, fragment));
            }
        }
        // Keep only the relationships something still uses, plus those
        // used without a reference in the sheet (comments).
        if sheet.fragments.is_empty() && sheet.exts.is_empty() && sheet.rels.is_empty() {
            return Ok(None);
        }
        Ok(Some((sheet, targets)))
    }

    /// `fragment` with its relationship ids renamed, noting the namespaces
    /// it needs; `None` (and noted as lost) when it points at something not
    /// kept.
    fn carry(
        &mut self,
        top: &xml::Top,
        fragment: &str,
        r_prefixes: &[String],
        renamed: &HashMap<String, String>,
        sheet: &mut KeptSheet,
        ignorable: &BTreeSet<String>,
    ) -> Option<String> {
        match rename_ids(fragment, r_prefixes, renamed) {
            Ok(Some((text, prefixes))) => {
                for prefix in prefixes {
                    match top.namespace(&prefix) {
                        Some(uri) => {
                            sheet.namespaces.insert(prefix.clone(), uri.to_owned());
                            if ignorable.contains(&prefix) {
                                sheet.ignorable.insert(prefix);
                            }
                        }
                        None => {
                            self.lose(unreadable());
                            return None;
                        }
                    }
                }
                Some(text)
            }
            Ok(None) => None,
            Err(err) => {
                log::warn!("could not keep a part of a sheet: {err}");
                self.lose(unreadable());
                None
            }
        }
    }

    /// Copies the parts in `queue` and everything they point at.
    fn copy_parts<R: Read + std::io::Seek>(
        &mut self,
        zip: &mut ZipArchive<R>,
        types: &ContentTypes,
        mut queue: VecDeque<String>,
        parts_in_file: bool,
    ) {
        // What each part points at, to pass its owners on.
        let mut children: BTreeMap<String, Vec<String>> = BTreeMap::new();
        while let Some(path) = queue.pop_front() {
            if self.parts.contains_key(&path) {
                continue;
            }
            if written_by_engine(&path) {
                self.lose(OBJECTS);
                continue;
            }
            let bytes = if parts_in_file {
                zip.index_for_name(&path).map(|_| Bytes::InFile)
            } else {
                read_bytes(zip, &path).map(|b| Bytes::Here(b.into()))
            };
            let (Some(bytes), Some(content_type)) = (bytes, types.of(&path)) else {
                // A missing part: Excel would complain about it too.
                log::warn!("part {path} is missing or has no content type");
                continue;
            };
            self.parts.insert(
                path.clone(),
                KeptPart {
                    bytes,
                    content_type: Some(content_type.to_owned()),
                },
            );
            let rels_path = xml::rels_path(&path);
            let Some(rels_bytes) = read_bytes(zip, &rels_path) else {
                continue;
            };
            if let Some(rels) = std::str::from_utf8(&rels_bytes)
                .ok()
                .and_then(|t| xml::rels(t.trim_start_matches('\u{feff}')).ok())
            {
                let dir = xml::folder(&path).to_owned();
                for rel in rels.iter().filter(|r| !r.external) {
                    if let Some(target) = xml::resolve(&dir, &rel.target) {
                        children
                            .entry(path.clone())
                            .or_default()
                            .push(target.clone());
                        queue.push_back(target);
                    }
                }
            }
            self.parts.insert(
                rels_path,
                KeptPart {
                    bytes: match parts_in_file {
                        true => Bytes::InFile,
                        false => Bytes::Here(rels_bytes.into()),
                    },
                    content_type: None,
                },
            );
        }
        // Owners pass down to what their parts point at.
        let mut changed = true;
        while changed {
            changed = false;
            for (parent, kids) in &children {
                let Some(owners) = self.owners.get(parent).cloned() else {
                    continue;
                };
                for kid in kids {
                    let entry = self.owners.entry(kid.clone()).or_default();
                    for owner in &owners {
                        changed |= entry.insert(*owner);
                    }
                }
            }
        }
        self.leads_to = children;
    }

    /// Rich text inside cells, which no part of the save keeps. Every cell
    /// format is kept: fs-calc reads and writes styles.xml itself.
    fn check_formatting<R: Read + std::io::Seek>(
        &mut self,
        zip: &mut ZipArchive<R>,
        workbook_dir: &str,
        workbook_rels: &[Rel],
    ) {
        let path = workbook_rels
            .iter()
            .find(|r| r.kind() == "sharedStrings")
            .and_then(|r| xml::resolve(workbook_dir, &r.target));
        if let Some(path) = path
            && part_contains(zip, &path, &[b"<r>", b"<r "])
        {
            self.lose("Text with mixed formatting inside a cell (it keeps one format)");
        }
    }

    /// The parts read from the original file that `adjusted` (made from
    /// this) writes changed, or leaves out.
    pub(crate) fn changed_in(&self, adjusted: &Kept) -> Vec<String> {
        let in_file = |part: &KeptPart| matches!(part.bytes, Bytes::InFile);
        self.parts
            .iter()
            .filter(|(path, part)| in_file(part) && !adjusted.parts.get(*path).is_some_and(in_file))
            .map(|(path, _)| path.clone())
            .collect()
    }

    /// The sheets' pictures, charts and shapes go to the engine, which
    /// moves them with the cells.
    pub(crate) fn give_drawings(&mut self, engine: &mut IronCalcEngine) {
        if self.raws.is_empty() {
            return;
        }
        let theme = ChartTheme::of(engine.styles());
        let (sheets, names) = (engine.sheet_names(), engine.defined_names());
        let chart = |raw: drawing::RawChart| {
            let text = raw.text.unwrap_or_default();
            if raw.newer {
                return Chart::placeholder(chart::newer_kind(&text));
            }
            match chart::read(&text, Some(raw.path.as_str().into()), &theme) {
                // The cells say what the file repeats of them.
                Ok(chart) => chart.without_saved(&sheets, &names),
                Err(why) => {
                    log::warn!("could not read {}: {why}", raw.path);
                    Chart::placeholder("Chart that can't be read")
                }
            }
        };
        for sheet in 0..engine.sheet_names().len() {
            let Ok(sheet) = u32::try_from(sheet) else {
                return;
            };
            let Some(id) = engine.sheet_key(sheet) else {
                continue;
            };
            let Some((part, raws)) = self.raws.remove(&id) else {
                continue;
            };
            let needs_sizes = drawing::need_sizes(&raws);
            let given = engine.sizes(sheet).and_then(|sizes| {
                let drawn = Arc::new(drawing::resolve(raws, &part, &sizes, &chart));
                engine.set_drawings(sheet, Some(drawn.clone()))?;
                Ok(drawn)
            });
            match given {
                Ok(drawn) => {
                    let opened = AsOpened {
                        part,
                        drawn,
                        needs_sizes,
                    };
                    self.drawings.insert(id, opened);
                }
                Err(why) => log::warn!("the drawings of sheet {sheet} stay as they are: {why}"),
            }
        }
        self.raws.clear();
    }

    /// The bytes of image `path` of the file as it was opened, when they
    /// aren't in the file.
    fn held_part(&self, path: &str) -> Option<&[u8]> {
        self.parts.get(path)?.bytes.held()
    }

    /// The bytes of a picture's image. Any thread.
    pub fn image(&self, media: &Media, source: Option<&Source>) -> Result<Vec<u8>, String> {
        match media {
            Media::New(image) => Ok(image.bytes.clone()),
            Media::Part(path) => match (self.held_part(path), source) {
                (Some(bytes), _) => Ok(bytes.to_vec()),
                (None, Some(source)) => source.part(path),
                (None, None) => Err(format!("{path} isn't held")),
            },
        }
    }

    /// Writes the charts the engine holds that don't say what their parts
    /// do, with `values` as what their references hold. The part of each,
    /// by its object's id.
    fn write_charts(
        &mut self,
        removed: &BTreeSet<u32>,
        drawings: &HashMap<u32, (Drawings, Sizes)>,
        values: &HashMap<u64, Vec<Arc<Points>>>,
        original: &Originals<'_>,
    ) -> Result<HashMap<u64, String>, String> {
        // The same order every time, for the numbers of new parts.
        let sheets: BTreeMap<&u32, &Drawings> = drawings
            .iter()
            .filter(|(id, _)| !removed.contains(id))
            .map(|(id, (drawn, _))| (id, drawn))
            .collect();
        let held: Vec<(&Drawn, &Chart)> = sheets
            .into_values()
            .flat_map(|drawn| drawn.iter())
            .filter_map(|d| Some((d, &**d.chart.as_ref()?)))
            .filter(|(d, c)| c.part.is_some() || d.origin.is_none())
            .collect();
        let mut paths: HashMap<u64, String> = HashMap::new();
        let mut taken: BTreeSet<&str> = BTreeSet::new();
        for (d, c) in &held {
            if let (Some(origin), Some(part)) = (&d.origin, &c.part)
                && !origin.copy
                && taken.insert(part)
            {
                paths.insert(d.id, part.to_string());
            }
        }
        for (d, c) in held {
            let none = Vec::new();
            let values = values.get(&c.version).unwrap_or(&none);
            if let Some(path) = paths.get(&d.id) {
                let was = self.part_text(path, original)?;
                if !chart::says(&was, c, values) {
                    self.put(path, chart::write(c, values), Some(chart::CHART_TYPE));
                }
                continue;
            }
            let path = format!("xl/charts/chart{}.xml", self.next_number("xl/charts/chart"));
            self.put(&path, chart::write(c, values), Some(chart::CHART_TYPE));
            if let Some(from) = &c.part {
                self.copy_companions(from, &path, original)?;
            }
            paths.insert(d.id, path);
        }
        Ok(paths)
    }

    /// What chart part `from` points at, for its copy `to`: its styles and
    /// the shapes drawn on it copied too, images shared.
    fn copy_companions(
        &mut self,
        from: &str,
        to: &str,
        original: &Originals<'_>,
    ) -> Result<(), String> {
        let rels_path = xml::rels_path(from);
        if !self.parts.contains_key(&rels_path) {
            return Ok(());
        }
        let mut rels = xml::rels(&self.part_text(&rels_path, original)?)?;
        let mut leads_to = Vec::new();
        for rel in rels.iter_mut().filter(|r| !r.external) {
            let Some(mut path) = xml::resolve(xml::folder(from), &rel.target) else {
                continue;
            };
            let own = matches!(
                rel.kind(),
                "chartStyle" | "chartColorStyle" | "chartUserShapes"
            );
            if let Some(part) = self.parts.get(&path).filter(|_| own).cloned() {
                let (name, ext) = path.rsplit_once('.').unwrap_or((&path, "xml"));
                let stem = name.trim_end_matches(|c: char| c.is_ascii_digit());
                let new = format!("{stem}{}.{ext}", self.next_number(stem));
                // Copied here: the file has no part of that name.
                let text = self.part_text(&path, original)?;
                self.put(&new, text, part.content_type.as_deref());
                let (old_rels, new_rels) = (xml::rels_path(&path), xml::rels_path(&new));
                if self.parts.contains_key(&old_rels) {
                    let text = self.part_text(&old_rels, original)?;
                    self.put(&new_rels, text, None);
                }
                if let Some(to) = self.leads_to.get(&path).cloned() {
                    self.leads_to.insert(new.clone(), to);
                }
                path = new;
            }
            rel.target = format!("/{}", encode_target(&path));
            leads_to.push(path);
        }
        self.put(&xml::rels_path(to), xml::rels_xml(&rels), None);
        self.leads_to.insert(to.to_owned(), leads_to);
        Ok(())
    }

    /// The text of a kept part, from here or the original file.
    fn part_text(&self, path: &str, original: &Originals<'_>) -> Result<String, String> {
        let bytes = match self.held_part(path) {
            Some(bytes) => bytes.to_vec(),
            None => original.read(path)?,
        };
        utf8_text(bytes).ok_or_else(|| format!("{path} isn't text"))
    }

    /// Part `path` is `text` now.
    fn put(&mut self, path: &str, text: String, content_type: Option<&str>) {
        self.parts.insert(
            path.to_owned(),
            KeptPart {
                bytes: Bytes::Here(text.into_bytes().into()),
                content_type: content_type.map(str::to_owned),
            },
        );
    }

    /// Writes the drawings of the sheets whose pictures, charts and shapes
    /// aren't as they were opened; `charts`: the parts of the charts; `drawings`: what each sheet has now.
    fn compose_drawings(
        &mut self,
        opened: &Kept,
        removed: &BTreeSet<u32>,
        drawings: &HashMap<u32, (Drawings, Sizes)>,
        charts: &HashMap<u64, String>,
        original: &Originals<'_>,
    ) -> Result<(), String> {
        // A chart that shared its part with another has its own now.
        let moved_part = |drawn: &Drawings| {
            drawn.iter().any(|d| {
                let was = d.chart.as_ref().and_then(|c| c.part.as_deref());
                was != charts.get(&d.id).map(String::as_str) && charts.contains_key(&d.id)
            })
        };
        let mut changed: Vec<u32> = drawings
            .iter()
            .filter(|(id, (drawn, _))| {
                opened.drawings.get(*id).is_none_or(|was| {
                    was.needs_sizes || !Arc::ptr_eq(drawn, &was.drawn) && **drawn != *was.drawn
                }) || moved_part(drawn)
            })
            .map(|(id, _)| *id)
            .collect();
        changed.extend(
            opened
                .drawings
                .keys()
                .filter(|id| !drawings.contains_key(id)),
        );
        changed.retain(|id| !removed.contains(id));
        // The same order every time, for the numbers of new parts.
        changed.sort_unstable();
        if changed.is_empty() {
            return Ok(());
        }
        let read = |path: &str| -> Result<String, String> {
            let bytes = match opened.held_part(path) {
                Some(bytes) => bytes.to_vec(),
                None => original.read(path)?,
            };
            utf8_text(bytes).ok_or_else(|| format!("{path} isn't text"))
        };
        let mut composer = drawing::Composer {
            parts: HashMap::new(),
            read: Box::new(|path| {
                let rels_path = xml::rels_path(path);
                let rels = match opened.parts.contains_key(&rels_path) {
                    true => xml::rels(&read(&rels_path)?)?,
                    false => Vec::new(),
                };
                drawing::Part::new(path, read(path)?, rels)
            }),
            images: BTreeMap::new(),
            next_image: opened.next_number("xl/media/image"),
            charts,
        };
        let mut next_drawing = self.next_number("xl/drawings/drawing");
        for id in changed {
            let own = opened.drawings.get(&id).map(|was| &was.part);
            let Some((drawn, sizes)) = drawings.get(&id) else {
                // Every one of them deleted.
                if let Some(sheet) = self.sheets.get_mut(&id) {
                    sheet.drop_drawing();
                }
                continue;
            };
            let path = match own {
                Some(part) => part.to_string(),
                None => {
                    next_drawing += 1;
                    format!("xl/drawings/drawing{}.xml", next_drawing - 1)
                }
            };
            let written = composer.compose(&path, own, drawn, sizes)?;
            let rels_path = xml::rels_path(&path);
            let rels = xml::rels_xml(&written.rels);
            if own.is_some() && read(&path)? == written.text {
                // As it was: copied with the rest.
                continue;
            }
            let dir = xml::folder(&path);
            let targets = written.rels.iter().filter(|r| !r.external);
            let targets = targets.filter_map(|r| xml::resolve(dir, &r.target));
            self.leads_to.insert(path.clone(), targets.collect());
            if written.rels.is_empty() {
                self.parts.remove(&rels_path);
            } else {
                self.parts.insert(
                    rels_path,
                    KeptPart {
                        bytes: Bytes::Here(rels.into_bytes().into()),
                        content_type: None,
                    },
                );
            }
            self.parts.insert(
                path.clone(),
                KeptPart {
                    bytes: Bytes::Here(written.text.into_bytes().into()),
                    content_type: Some(DRAWING_TYPE.to_owned()),
                },
            );
            if own.is_none() {
                self.sheets.entry(id).or_default().add_drawing(&path);
            }
        }
        for (path, image) in composer.images.into_values() {
            let content_type = match image.ext {
                "jpg" => "image/jpeg",
                "gif" => "image/gif",
                "svg" => "image/svg+xml",
                _ => "image/png",
            };
            self.parts.insert(
                path,
                KeptPart {
                    bytes: Bytes::Image(image),
                    content_type: Some(content_type.to_owned()),
                },
            );
        }
        Ok(())
    }

    /// The number after those of the parts named `stem` and a number.
    fn next_number(&self, stem: &str) -> u32 {
        let numbers = self.parts.keys().filter_map(|path| {
            let rest = path.strip_prefix(stem)?;
            rest.split('.').next()?.parse::<u32>().ok()
        });
        numbers.max().unwrap_or(0).saturating_add(1)
    }

    /// Leaves out the parts nothing leads to any more: `dropped` ones, and
    /// what only they or the `removed` sheets led to.
    fn drop_unreachable(&mut self, removed: &BTreeSet<u32>, dropped: &BTreeSet<String>) {
        let mut reached: BTreeSet<String> = BTreeSet::new();
        let mut queue: Vec<String> = Vec::new();
        for (_, sheet) in self.sheets.iter().filter(|(id, _)| !removed.contains(id)) {
            let targets = sheet.rels.iter().filter(|r| !r.external);
            queue.extend(targets.filter_map(|r| xml::resolve(&sheet.source_dir, &r.target)));
        }
        let targets = self.workbook_rels.iter().filter(|r| !r.external);
        queue.extend(targets.filter_map(|r| xml::resolve("xl", &r.target)));
        while let Some(path) = queue.pop() {
            if dropped.contains(&path) || reached.contains(&path) {
                continue;
            }
            queue.extend(self.leads_to.get(&path).into_iter().flatten().cloned());
            reached.insert(xml::rels_path(&path));
            reached.insert(path);
        }
        self.parts.retain(|path, _| reached.contains(path));
    }

    /// What was kept, moved as `changes` (rows and columns inserted or
    /// deleted, sheets renamed or deleted since the file was opened) move
    /// the workbook: the sheets' elements, their notes and tables, the
    /// charts' ranges; with `drawings`, what lies over each sheet's cells
    /// now. Parts still in the original file are read from `source`. What
    /// belonged only to deleted sheets, or lost all its cells, goes.
    pub(crate) fn adjusted(
        &self,
        changes: &[SheetChange],
        drawings: &HashMap<u32, (Drawings, Sizes)>,
        charts: &HashMap<u64, Vec<Arc<Points>>>,
        source: Option<&Held>,
    ) -> Result<Cow<'_, Kept>, String> {
        let as_opened = || {
            drawings.len() == self.drawings.len()
                && self.drawings.iter().all(|(id, was)| {
                    !was.needs_sizes
                        && drawings
                            .get(id)
                            .is_some_and(|(now, _)| Arc::ptr_eq(now, &was.drawn))
                })
        };
        if (changes.is_empty() || !self.has_parts()) && charts.is_empty() && as_opened() {
            return Ok(Cow::Borrowed(self));
        }
        let mut kept = self.clone();
        let removed: BTreeSet<u32> = changes
            .iter()
            .filter_map(|c| match c {
                SheetChange::Removed { sheet_id, .. } => Some(*sheet_id),
                _ => None,
            })
            .collect();
        // Each sheet's elements, change by change.
        for (id, sheet) in &mut kept.sheets {
            if removed.contains(id) {
                continue;
            }
            for change in changes {
                let own = matches!(change, SheetChange::Lines { sheet_id, .. } if sheet_id == id);
                let mut fragments = Vec::with_capacity(sheet.fragments.len());
                for (order, text) in std::mem::take(&mut sheet.fragments) {
                    if let Some(text) = shift::sheet_fragment(&text, change, own)? {
                        fragments.push((order, text));
                    }
                }
                sheet.fragments = fragments;
                let mut exts = Vec::with_capacity(sheet.exts.len());
                for text in std::mem::take(&mut sheet.exts) {
                    if let Some(text) = shift::sheet_fragment(&text, change, own)? {
                        exts.push(text);
                    }
                }
                sheet.exts = exts;
            }
        }
        // The parts.
        let mut dropped: BTreeSet<String> = BTreeSet::new();
        let original = Originals(source);
        let paths: Vec<String> = kept.parts.keys().cloned().collect();
        // The charts the engine holds: it moved them already.
        let held: BTreeSet<&str> = self
            .drawings
            .values()
            .flat_map(|o| o.drawn.iter())
            .filter_map(|d| d.chart.as_ref()?.part.as_deref())
            .collect();
        for path in paths {
            if held.contains(path.as_str()) {
                continue;
            }
            let owners = self.owners.get(&path).cloned().unwrap_or_default();
            if !owners.is_empty() && owners.iter().all(|o| removed.contains(o)) {
                // Goes, unless another sheet took something of it.
                continue;
            }
            let Some(part) = kept.parts.get(&path) else {
                continue;
            };
            let kind = part
                .content_type
                .as_deref()
                .map_or(PartKind::Other, PartKind::of);
            let relevant: Vec<&SheetChange> = changes
                .iter()
                .filter(|c| match (kind, c) {
                    (PartKind::Chart, _) => true,
                    (PartKind::Other, _) => false,
                    (_, SheetChange::Lines { sheet_id, .. }) => owners.contains(sheet_id),
                    (PartKind::Notes | PartKind::Vml, SheetChange::Moved { sheet_id, .. }) => {
                        owners.contains(sheet_id)
                    }
                    _ => false,
                })
                .collect();
            if relevant.is_empty() {
                continue;
            }
            let bytes = match part.bytes.held() {
                Some(bytes) => bytes.to_vec(),
                None => original.read(&path)?,
            };
            let Ok(mut text) = String::from_utf8(bytes) else {
                log::warn!("{path} isn't UTF-8: left where it was");
                continue;
            };
            let mut gone = false;
            for change in relevant {
                let next = match (kind, change) {
                    (PartKind::Chart, change) => shift::chart(&text, change),
                    (PartKind::Notes, SheetChange::Lines { shift, .. }) => {
                        shift::notes(&text, shift)
                    }
                    (PartKind::Vml, SheetChange::Lines { shift, .. }) => {
                        Ok(Some(shift::vml(&text, shift)))
                    }
                    (PartKind::Notes, SheetChange::Moved { cells, .. }) => {
                        shift::moved_notes(&text, &cells.iter().copied().collect())
                    }
                    (PartKind::Vml, SheetChange::Moved { cells, .. }) => Ok(Some(
                        shift::moved_vml(&text, &cells.iter().copied().collect()),
                    )),
                    (
                        PartKind::Table,
                        SheetChange::Lines {
                            shift,
                            table_columns,
                            ..
                        },
                    ) => {
                        let name = shift::table_name(&text);
                        let added: Vec<(u32, String)> = table_columns
                            .iter()
                            .filter(|(t, _, _)| Some(t) == name.as_ref())
                            .map(|(_, place, column)| (*place, column.clone()))
                            .collect();
                        shift::table(&text, shift, &added)
                    }
                    _ => Ok(Some(text.clone())),
                };
                match next {
                    Ok(Some(next)) => text = next,
                    Ok(None) => {
                        gone = true;
                        break;
                    }
                    Err(why) => {
                        // Better a part a little off than a lost save.
                        log::warn!("{path} couldn't follow the change: {why}");
                    }
                }
            }
            if gone {
                dropped.insert(path);
                continue;
            }
            if let Some(part) = kept.parts.get_mut(&path) {
                part.bytes = Bytes::Here(text.into_bytes().into());
            }
        }
        let parts = kept.write_charts(&removed, drawings, charts, &original)?;
        kept.compose_drawings(self, &removed, drawings, &parts, &original)?;
        kept.drop_unreachable(&removed, &dropped);
        if dropped.is_empty() {
            return Ok(Cow::Owned(kept));
        }
        // What points at the parts that went: the sheets' relationships
        // and their `<tablePart>`s.
        for sheet in kept.sheets.values_mut() {
            let gone_ids: BTreeSet<String> = sheet
                .rels
                .iter()
                .filter(|r| {
                    !r.external
                        && xml::resolve(&sheet.source_dir, &r.target)
                            .is_some_and(|p| dropped.contains(&p))
                })
                .map(|r| r.id.clone())
                .collect();
            if gone_ids.is_empty() {
                continue;
            }
            sheet.rels.retain(|r| !gone_ids.contains(&r.id));
            let mut fragments = Vec::with_capacity(sheet.fragments.len());
            for (order, text) in std::mem::take(&mut sheet.fragments) {
                let kept_text = shift::rewrite(
                    &text,
                    &mut |names, attrs| {
                        let points_at_gone = attrs.iter().any(|(k, v)| {
                            k.contains(':') && !k.starts_with("xmlns") && gone_ids.contains(v)
                        });
                        if points_at_gone && names.len() > 1 {
                            shift::TagAct::Drop
                        } else {
                            shift::TagAct::Keep
                        }
                    },
                    &mut |_, _| shift::TextAct::Keep,
                )?;
                if let Some(text) = kept_text {
                    fragments.push((order, text));
                }
            }
            sheet.fragments = fragments;
        }
        Ok(Cow::Owned(kept))
    }

    /// Puts what was kept into `package`, the parts the engine wrote: each
    /// sheet's kept elements into its XML, the relationships and content
    /// types they need, the links to other workbooks. The kept parts
    /// themselves are added by [`Kept::write`].
    pub fn merge(&self, package: &mut Package) -> Result<(), String> {
        let text = |package: &Package, path: &str| {
            plain(package, path)
                .and_then(|b| std::str::from_utf8(b).ok())
                .map(|t| t.trim_start_matches('\u{feff}').to_owned())
                .ok_or_else(|| format!("the engine wrote no {path}"))
        };
        let mut types = ContentTypes::parse(&text(package, "[Content_Types].xml")?)?;
        let workbook_xml = text(package, "xl/workbook.xml")?;
        let info = read_workbook(&workbook_xml)?;
        let mut workbook_rels = xml::rels(&text(package, "xl/_rels/workbook.xml.rels")?)?;
        for entry in &info.sheets {
            let Some(kept) = self.sheets.get(&entry.sheet_id) else {
                continue;
            };
            let Some(path) = workbook_rels
                .iter()
                .find(|r| r.id == entry.rel_id)
                .and_then(|r| xml::resolve("xl", &r.target))
            else {
                continue;
            };
            let Some(Body::Streamed(part)) = package
                .parts
                .iter_mut()
                .find(|(name, _)| *name == path)
                .map(|(_, body)| body)
            else {
                return Err(format!("the engine wrote no {path}"));
            };
            // The cells stay where they are: the rest is spliced around a
            // mark in their place.
            let mut sheet_xml = format!(
                "{}{CELLS_MARK}{}",
                String::from_utf8_lossy(&part.head),
                String::from_utf8_lossy(&part.tail)
            );
            let mut kept = kept.clone();
            tab_color_into(&mut sheet_xml, &mut kept);
            if let Some(id) = &kept.printer
                && kept.rels.iter().any(|r| r.id == *id)
            {
                let tag = format!("<pageSetup xmlns:r=\"{REL_NS}\" r:id=\"{id}\" ");
                sheet_xml = sheet_xml.replacen("<pageSetup ", &tag, 1);
            }
            let kept = &kept;
            let spliced = splice(&sheet_xml, kept)?;
            let at = spliced
                .find(CELLS_MARK)
                .ok_or("the sheet's cells were lost while putting back what was kept")?;
            part.head = spliced.as_bytes()[..at].to_vec();
            part.tail = spliced.as_bytes()[at + CELLS_MARK.len()..].to_vec();
            if !kept.rels.is_empty() {
                let rels_path = xml::rels_path(&path);
                let mut rels = match text(package, &rels_path) {
                    Ok(t) => xml::rels(&t)?,
                    Err(_) => Vec::new(),
                };
                let same_dir = xml::folder(&path) == kept.source_dir;
                for rel in &kept.rels {
                    let mut rel = rel.clone();
                    if !rel.external && !same_dir {
                        let resolved =
                            xml::resolve(&kept.source_dir, &rel.target).unwrap_or_default();
                        rel.target = format!("/{}", encode_target(&resolved));
                    }
                    rels.push(rel);
                }
                set_plain(package, &rels_path, xml::rels_xml(&rels).into_bytes());
            }
        }
        if !self.external_refs.is_empty() {
            // After `<sheets>`, in the original order (`CT_Workbook`).
            let refs: String = self
                .external_refs
                .iter()
                .map(|id| format!("<externalReference r:id=\"{}\"/>", xml::escape(id)))
                .collect();
            let block = format!("</sheets><externalReferences>{refs}</externalReferences>");
            if !workbook_xml.contains("</sheets>") {
                return Err("the engine wrote no sheet list".to_owned());
            }
            let workbook_out = workbook_xml.replacen("</sheets>", &block, 1);
            set_plain(package, "xl/workbook.xml", workbook_out.into_bytes());
        }
        if !self.workbook_rels.is_empty() {
            workbook_rels.extend(self.workbook_rels.iter().cloned());
            set_plain(
                package,
                "xl/_rels/workbook.xml.rels",
                xml::rels_xml(&workbook_rels).into_bytes(),
            );
        }
        if !self.parts.is_empty() {
            for (path, part) in &self.parts {
                if let Some(ct) = &part.content_type
                    && types.of(path) != Some(ct.as_str())
                {
                    types.overrides.insert(path.clone(), ct.clone());
                }
            }
            set_plain(package, "[Content_Types].xml", types.to_xml().into_bytes());
        }
        Ok(())
    }

    /// Zips `package` (after [`Kept::merge`]) and the kept parts into
    /// `out`: those held here, and those still in `source`, the original
    /// file, copied as they are stored there.
    pub(crate) fn write<W: Write>(
        &self,
        package: &Package,
        out: W,
        source: Option<&Held>,
    ) -> Result<W, String> {
        let io = |e: std::io::Error| e.to_string();
        let mut zip = ZipOut::new(out);
        for (name, body) in &package.parts {
            if self.parts.contains_key(name) {
                // Ours replaces it (never expected: paths are checked).
                continue;
            }
            match body {
                Body::Plain(bytes) => zip.add(name, bytes, true).map_err(io)?,
                Body::Streamed(part) => zip.add_streamed(name, part).map_err(io)?,
            }
        }
        let original = Originals(source);
        for (name, part) in &self.parts {
            let mut add = |bytes: &[u8]| zip.add(name, bytes, !is_compressed(name)).map_err(io);
            if let Some(bytes) = part.bytes.held() {
                add(bytes)?;
                continue;
            }
            let mut archive = match original.find(name)? {
                Found::Bytes(bytes) => {
                    add(bytes)?;
                    continue;
                }
                Found::In(archive) => archive,
            };
            let index = archive
                .index_for_name(name)
                .ok_or_else(|| format!("{name} is missing from the original file"))?;
            let mut file = archive.by_index_raw(index).map_err(|e| e.to_string())?;
            let method = match file.compression() {
                zip::CompressionMethod::Stored => Some(0),
                zip::CompressionMethod::Deflated => Some(8),
                _ => None,
            };
            if let Some(method) = method {
                let (crc, compressed_size, size) =
                    (file.crc32(), file.compressed_size(), file.size());
                zip.add_raw(
                    name,
                    RawPart {
                        method,
                        crc,
                        compressed_size,
                        size,
                        data: &mut file,
                    },
                )
                .map_err(io)?;
            } else {
                // Another compression: written again as deflate.
                drop(file);
                let bytes = read_bytes(&mut archive, name)
                    .ok_or_else(|| format!("{name} couldn't be read from the original file"))?;
                zip.add(name, &bytes, !is_compressed(name)).map_err(io)?;
            }
        }
        zip.finish().map_err(io)
    }
}

/// The parts as they were in the file the workbook was opened from.
struct Originals<'h>(Option<&'h Held>);

impl<'h> Originals<'h> {
    fn find(&self, path: &str) -> Result<Found<'h>, String> {
        self.0
            .ok_or("the original file isn't open any more")?
            .find(path)
    }

    fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        self.0
            .ok_or("the original file isn't open any more")?
            .read(path)
    }
}
/// The kinds of kept parts that follow structure changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PartKind {
    Vml,
    Notes,
    Table,
    Chart,
    Other,
}

impl PartKind {
    fn of(content_type: &str) -> Self {
        match content_type {
            "application/vnd.openxmlformats-officedocument.vmlDrawing" => PartKind::Vml,
            "application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml"
            | "application/vnd.ms-excel.threadedcomments+xml" => PartKind::Notes,
            "application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml" => {
                PartKind::Table
            }
            "application/vnd.openxmlformats-officedocument.drawingml.chart+xml"
            | "application/vnd.ms-office.chartex+xml" => PartKind::Chart,
            _ => PartKind::Other,
        }
    }
}

/// The sheet the engine wrote has its tab color and whether a filter hides
/// rows (a `<sheetPr>` with only those): with a kept `<sheetPr>` (code name,
/// page setup, outline settings), the engine's goes and its `<tabColor>` and
/// `filterMode` take the place of the kept ones.
fn tab_color_into(sheet_xml: &mut String, kept: &mut KeptSheet) {
    let Some(at) = kept.fragments.iter().position(|(order, _)| *order == 0) else {
        return;
    };
    let mut tab = None;
    let mut filtered = false;
    // The engine's comes right after the root tag, before any cell.
    if let Some(start) = sheet_xml.find("<sheetPr")
        && let Some(len) = sheet_xml[start..].find("</sheetPr>")
        && let Some(gt) = sheet_xml[start..start + len].find('>')
    {
        filtered = sheet_xml[start..start + gt].contains("filterMode=\"1\"");
        let inside = &sheet_xml[start + gt + 1..start + len];
        tab = Some(inside.to_owned()).filter(|t| !t.is_empty());
        sheet_xml.replace_range(start..start + len + "</sheetPr>".len(), "");
    }
    let fragment = &kept.fragments[at].1;
    let without = shift::rewrite(
        fragment,
        &mut |names, _| {
            let ours = |n: &String| n == "tabColor" || n == "pageSetUpPr";
            if names.len() > 1 && names.last().is_some_and(ours) {
                shift::TagAct::Drop
            } else {
                shift::TagAct::Keep
            }
        },
        &mut |_, _| shift::TextAct::Keep,
    );
    let Ok(Some(mut text)) = without else {
        return;
    };
    set_filter_mode(&mut text, filtered);
    if let Some(tab) = tab {
        // `tabColor` comes first in `<sheetPr>`, `pageSetUpPr` last.
        let (tab, page) = tab.split_at(tab.find("<pageSetUpPr").unwrap_or(tab.len()));
        let Some(gt) = text.find('>') else {
            return;
        };
        if text[..gt].ends_with('/') {
            let name_end = text[1..]
                .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
                .map_or(gt, |i| i + 1);
            let name = text[1..name_end].to_owned();
            text = format!("{}>{tab}{page}</{name}>", &text[..gt - 1]);
        } else {
            if let Some(end) = text.rfind("</") {
                text.insert_str(end, page);
            }
            text.insert_str(gt + 1, tab);
        }
    }
    kept.fragments[at].1 = text;
}

/// Says in a kept `<sheetPr>`'s tag whether a filter hides rows now.
fn set_filter_mode(text: &mut String, filtered: bool) {
    let Some(gt) = text.find('>') else {
        return;
    };
    if let Some(start) = text[..gt].find(" filterMode=") {
        let value = start + " filterMode=".len();
        let quote = text[value..].chars().next().unwrap_or('"');
        if let Some(len) = text[value + 1..gt].find(quote) {
            text.replace_range(start..value + len + 2, "");
        }
    }
    if filtered {
        let name_end = text[1..]
            .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
            .map_or(1, |i| i + 1);
        text.insert_str(name_end, " filterMode=\"1\"");
    }
}

/// Stands in for a sheet's cells while kept elements are spliced around
/// them.
const CELLS_MARK: &str = "FS-CELLS-GO-HERE-7f3a";

/// Pictures are compressed already: deflating them again costs time for
/// nothing (a workbook of 1,563 PNGs: 6.7 s).
fn is_compressed(name: &str) -> bool {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "wdp"
    )
}

fn plain<'p>(package: &'p Package, path: &str) -> Option<&'p Vec<u8>> {
    package.parts.iter().find_map(|(name, body)| match body {
        Body::Plain(bytes) if name == path => Some(bytes),
        _ => None,
    })
}

fn set_plain(package: &mut Package, path: &str, bytes: Vec<u8>) {
    match package.parts.iter_mut().find(|(name, _)| name == path) {
        Some((_, body)) => *body = Body::Plain(bytes),
        None => package.parts.push((path.to_owned(), Body::Plain(bytes))),
    }
}

/// The `uri` attribute of an `<ext>` element.
fn ext_uri(ext: &str) -> String {
    let mut reader = Reader::from_str(ext);
    loop {
        match reader.read_event() {
            Ok(Event::Start(tag) | Event::Empty(tag)) => {
                return xml::attr(&xml::attrs(&tag), "uri").unwrap_or("").to_owned();
            }
            Ok(Event::Eof) | Err(_) => return String::new(),
            _ => {}
        }
    }
}

/// `fragment` with the relationship ids (attributes in the relationships
/// namespace, written with one of `r_prefixes`) renamed, and the prefixes
/// it uses without declaring them. `None` when an id isn't renamed (its
/// relationship isn't kept).
fn rename_ids(
    fragment: &str,
    r_prefixes: &[String],
    renamed: &HashMap<String, String>,
) -> Result<Option<(String, BTreeSet<String>)>, String> {
    let mut reader = Reader::from_str(fragment);
    let mut used = BTreeSet::new();
    let mut declared = BTreeSet::new();
    // (start, end, new tag text)
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    loop {
        let before = usize::try_from(reader.buffer_position()).unwrap_or(0);
        let event = reader.read_event().map_err(|e| e.to_string())?;
        let after = usize::try_from(reader.buffer_position()).unwrap_or(0);
        let tag = match &event {
            Event::Start(t) | Event::Empty(t) => t,
            Event::Eof => break,
            _ => continue,
        };
        let name = tag.name().0;
        if let Some((p, _)) = name.split_once(':') {
            used.insert(p.to_owned());
        }
        let mut tag_text = fragment[before..after].to_owned();
        let mut changed = false;
        for attr in tag.attributes().with_checks(false).filter_map(Result::ok) {
            let key = attr.key.0;
            if let Some(p) = key.strip_prefix("xmlns:") {
                declared.insert(p.to_owned());
                continue;
            }
            if key == "xmlns" {
                continue;
            }
            let Some((prefix, _)) = key.split_once(':') else {
                continue;
            };
            if prefix != "xml" {
                used.insert(prefix.to_owned());
            }
            if !r_prefixes.iter().any(|r| r == prefix) {
                continue;
            }
            let raw = attr.value.as_ref();
            let Some(new) = renamed.get(raw) else {
                return Ok(None);
            };
            let mut done = false;
            for quote in ['"', '\''] {
                let old = format!("{key}={quote}{raw}{quote}");
                if tag_text.contains(&old) {
                    tag_text = tag_text.replacen(&old, &format!("{key}={quote}{new}{quote}"), 1);
                    done = true;
                    break;
                }
            }
            if !done {
                return Err(format!("could not rename {key} in {tag_text}"));
            }
            changed = true;
        }
        if changed {
            edits.push((before, after, tag_text));
        }
    }
    let mut out = String::with_capacity(fragment.len() + 16);
    let mut at = 0;
    for (start, end, text) in edits {
        out.push_str(&fragment[at..start]);
        out.push_str(&text);
        at = end;
    }
    out.push_str(&fragment[at..]);
    let needed = used.difference(&declared).cloned().collect();
    Ok(Some((out, needed)))
}

/// The sheet IronCalc wrote with `kept` put back in.
fn splice(sheet: &str, kept: &KeptSheet) -> Result<String, String> {
    let heights = SHEET_ORDER.iter().position(|n| *n == "sheetFormatPr");
    // The file's own default sizes instead of a new sheet's.
    let sheet = if kept.fragments.iter().any(|(o, _)| Some(*o) == heights) {
        Cow::Owned(sheet.replacen(fs_calc::OWN_ROW_HEIGHT, "", 1))
    } else {
        Cow::Borrowed(sheet)
    };
    let sheet = sheet.as_ref();
    let top = xml::top(sheet)?;
    let order_of = |name: &str| SHEET_ORDER.iter().position(|n| *n == xml::local(name));
    // (position, place in order, text)
    let mut inserts: Vec<(usize, usize, String)> = Vec::new();
    for (order, fragment) in &kept.fragments {
        let at = top
            .children
            .iter()
            .find(|c| order_of(&c.name).is_some_and(|o| o > *order))
            .map_or(top.root_end, |c| c.start);
        inserts.push((at, *order, fragment.clone()));
    }
    if !kept.exts.is_empty() {
        let exts = kept.exts.concat();
        match top
            .children
            .iter()
            .find(|c| xml::local(&c.name) == "extLst")
        {
            Some(ext_lst) => {
                let close = sheet[ext_lst.start..ext_lst.end]
                    .rfind("</")
                    .map_or(ext_lst.end, |i| ext_lst.start + i);
                inserts.push((close, SHEET_ORDER.len(), exts));
            }
            None => inserts.push((
                top.root_end,
                SHEET_ORDER.len(),
                format!("<extLst>{exts}</extLst>"),
            )),
        }
    }
    inserts.sort_by_key(|(at, order, _)| (*at, *order));
    // Namespace declarations the kept parts need, on the root tag.
    let mut declarations = String::new();
    for (prefix, uri) in &kept.namespaces {
        match top.namespace(prefix) {
            Some(existing) if existing == uri => {}
            Some(existing) => {
                return Err(format!(
                    "prefix {prefix} means {existing} in the new sheet but {uri} in the old"
                ));
            }
            None => declarations.push_str(&format!(" xmlns:{prefix}=\"{}\"", xml::escape(uri))),
        }
    }
    if !kept.ignorable.is_empty() {
        let mc = match top.prefixes_of(MC_NS).first() {
            Some(mc) => mc.clone(),
            None => {
                declarations.push_str(&format!(" xmlns:mc=\"{MC_NS}\""));
                "mc".to_owned()
            }
        };
        let list: Vec<&str> = kept.ignorable.iter().map(String::as_str).collect();
        declarations.push_str(&format!(" {mc}:Ignorable=\"{}\"", list.join(" ")));
    }
    let (tag_start, tag_end) = top.root_tag;
    let tag = &sheet[tag_start..tag_end];
    let close = if tag.ends_with("/>") { 2 } else { 1 };
    let mut out = String::with_capacity(sheet.len() + 4096);
    out.push_str(&sheet[..tag_end - close]);
    out.push_str(&declarations);
    out.push_str(&sheet[tag_end - close..tag_end]);
    let mut at = tag_end;
    for (pos, _, text) in inserts {
        out.push_str(&sheet[at..pos]);
        out.push_str(&text);
        at = pos;
    }
    out.push_str(&sheet[at..]);
    Ok(out)
}

/// A part path as a relationship target (a URI): spaces and `%` encoded.
pub(crate) fn encode_target(path: &str) -> String {
    path.replace('%', "%25").replace(' ', "%20")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A zip holding `parts`, deflated as Excel does.
    fn zip_of(parts: &[(&str, &[u8])]) -> ZipArchive<Cursor<Vec<u8>>> {
        let mut out = ZipOut::new(Vec::new());
        for (name, bytes) in parts {
            if let Err(err) = out.add(name, bytes, true) {
                panic!("{err}");
            }
        }
        match out.finish().map(Cursor::new).map(ZipArchive::new) {
            Ok(Ok(zip)) => zip,
            _ => panic!("no zip"),
        }
    }

    #[test]
    fn sheets_are_read_without_their_rows() {
        // Rows past a piece's end, a prefix, an outline in the last piece.
        let mut rows = String::new();
        for r in 1..=40_000 {
            rows.push_str(&format!(
                "<x:row r=\"{r}\"><x:c r=\"A{r}\"><x:v>{r}</x:v></x:c></x:row>"
            ));
        }
        let outlined = "<x:row r=\"40001\" outlineLevel=\"1\"/>";
        let head = "\u{feff}<x:worksheet xmlns:x=\"m\"><x:sheetPr/><x:sheetData>";
        let tail = "</x:sheetData><x:drawing r:id=\"rId1\"/></x:worksheet>";
        let plain = format!("{head}{rows}{tail}");
        let with_outline = format!("{head}{rows}{outlined}{tail}");
        let mut zip = zip_of(&[
            ("plain.xml", plain.as_bytes()),
            ("outline.xml", with_outline.as_bytes()),
            (
                "empty.xml",
                b"<worksheet><sheetData/><drawing/></worksheet>",
            ),
            ("none.xml", b"<worksheet><drawing/></worksheet>"),
            ("cut.xml", b"<worksheet><sheetData><row r=\"1\">"),
        ]);
        let expected = format!("{}{tail}", &head[3..]);
        assert_eq!(
            sheet_without_rows(&mut zip, "plain.xml"),
            Some((expected.clone(), false))
        );
        assert_eq!(
            sheet_without_rows(&mut zip, "outline.xml"),
            Some((expected, true))
        );
        assert_eq!(
            sheet_without_rows(&mut zip, "empty.xml"),
            Some((
                "<worksheet><sheetData/><drawing/></worksheet>".to_owned(),
                false
            ))
        );
        assert_eq!(
            sheet_without_rows(&mut zip, "none.xml"),
            Some(("<worksheet><drawing/></worksheet>".to_owned(), false))
        );
        assert_eq!(sheet_without_rows(&mut zip, "cut.xml"), None);
        assert!(part_contains(
            &mut zip,
            "outline.xml",
            &[b"outlineLevel=\"1\""]
        ));
        assert!(!part_contains(&mut zip, "plain.xml", &[b"<r>"]));
    }

    #[test]
    fn renames_relationship_ids_and_lists_prefixes() {
        let renamed: HashMap<String, String> = [("rId3".to_owned(), "fs1".to_owned())].into();
        let r = vec!["r".to_owned()];
        let got = rename_ids(r#"<drawing r:id="rId3"/>"#, &r, &renamed);
        assert_eq!(
            got,
            Ok(Some((
                r#"<drawing r:id="fs1"/>"#.to_owned(),
                ["r".to_owned()].into()
            )))
        );
        // A reference to something not kept drops the fragment.
        assert_eq!(
            rename_ids(r#"<drawing r:id="rId9"/>"#, &r, &renamed),
            Ok(None)
        );
        // Prefixes declared inside aren't needed from the root.
        let ext = r#"<ext uri="u" xmlns:x14="x14ns"><x14:a xr:b="1"/></ext>"#;
        let got = rename_ids(ext, &r, &renamed).ok().flatten().map(|(_, p)| p);
        assert_eq!(got, Some(["xr".to_owned()].into()));
    }

    #[test]
    fn splices_in_schema_order() {
        let sheet = r#"<?xml version="1.0"?><worksheet xmlns="m" xmlns:r="rel"><dimension ref="A1"/><sheetViews/><sheetFormatPr defaultRowHeight="15"/><sheetData/><mergeCells/><hyperlinks/></worksheet>"#;
        let kept = KeptSheet {
            fragments: vec![
                (
                    SHEET_ORDER
                        .iter()
                        .position(|n| *n == "drawing")
                        .unwrap_or(0),
                    "<drawing r:id=\"fs1\"/>".to_owned(),
                ),
                (
                    SHEET_ORDER
                        .iter()
                        .position(|n| *n == "sheetPr")
                        .unwrap_or(0),
                    "<sheetPr><tabColor rgb=\"FFFF0000\"/></sheetPr>".to_owned(),
                ),
                (
                    SHEET_ORDER
                        .iter()
                        .position(|n| *n == "phoneticPr")
                        .unwrap_or(0),
                    "<phoneticPr fontId=\"1\"/>".to_owned(),
                ),
                (
                    SHEET_ORDER
                        .iter()
                        .position(|n| *n == "sheetFormatPr")
                        .unwrap_or(0),
                    "<sheetFormatPr defaultRowHeight=\"14.4\"/>".to_owned(),
                ),
                (
                    SHEET_ORDER
                        .iter()
                        .position(|n| *n == "autoFilter")
                        .unwrap_or(0),
                    "<autoFilter ref=\"A1:B2\"/>".to_owned(),
                ),
            ],
            exts: vec!["<ext uri=\"x\"/>".to_owned()],
            namespaces: [("x14ac".to_owned(), "ac".to_owned())].into(),
            ignorable: ["x14ac".to_owned()].into(),
            ..KeptSheet::default()
        };
        let got = splice(sheet, &kept);
        assert_eq!(
            got.as_deref(),
            Ok(
                r#"<?xml version="1.0"?><worksheet xmlns="m" xmlns:r="rel" xmlns:x14ac="ac" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" mc:Ignorable="x14ac"><sheetPr><tabColor rgb="FFFF0000"/></sheetPr><dimension ref="A1"/><sheetViews/><sheetFormatPr defaultRowHeight="14.4"/><sheetData/><autoFilter ref="A1:B2"/><mergeCells/><phoneticPr fontId="1"/><hyperlinks/><drawing r:id="fs1"/><extLst><ext uri="x"/></extLst></worksheet>"#
            )
        );
    }
}
