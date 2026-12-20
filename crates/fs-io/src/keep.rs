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
//! The kept elements are positional (cell ranges, anchors): saving moves
//! them as the rows, columns and sheets moved since the file was opened
//! ([Kept::adjusted], `shift.rs`).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::io::{Cursor, Read, Write};

use fs_calc::{Body, Package, RawPart, SheetChange, ZipOut};
use quick_xml::Reader;
use quick_xml::events::Event;
use zip::ZipArchive;

use crate::shift;
use crate::source::Held;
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
const WRITTEN_BY_ENGINE: [&str; 10] = [
    "dimension",
    "sheetViews",
    "cols",
    "sheetData",
    "autoFilter",
    "mergeCells",
    "conditionalFormatting",
    "dataValidations",
    "hyperlinks",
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
const UNREADABLE: &str = "Parts of the file FastSpreadsheet couldn't read";
const OBJECTS: &str = "Some embedded objects";

/// One sheet's kept elements.
#[derive(Debug, Clone, Default)]
struct KeptSheet {
    /// The folder of the original sheet part.
    source_dir: String,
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

/// A part copied as it was (a drawing, an image, a chart, its `.rels`).
#[derive(Debug, Clone)]
struct KeptPart {
    /// `None`: copied from the original file when saving.
    bytes: Option<Vec<u8>>,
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
                kept.lose(UNREADABLE);
                return kept;
            }
        };
        if let Err(err) = kept.read_package(&mut zip, parts_in_file) {
            log::warn!("could not read the package: {err}");
            kept.lose(UNREADABLE);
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
                        self.lose(UNREADABLE);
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
                self.lose(UNREADABLE);
                continue;
            };
            match self.read_sheet(zip, &path) {
                Ok(Some((sheet, targets))) => {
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
                    self.lose(UNREADABLE);
                }
            }
        }
        self.copy_parts(zip, &types, queue, parts_in_file);
        self.check_formatting(zip, &workbook_dir, &workbook_rels);
        Ok(())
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
                            self.lose(UNREADABLE);
                            return None;
                        }
                    }
                }
                Some(text)
            }
            Ok(None) => None,
            Err(err) => {
                log::warn!("could not keep a part of a sheet: {err}");
                self.lose(UNREADABLE);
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
                zip.index_for_name(&path).map(|_| None)
            } else {
                read_bytes(zip, &path).map(Some)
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
                    bytes: (!parts_in_file).then_some(rels_bytes),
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
        self.parts
            .iter()
            .filter(|(path, part)| {
                part.bytes.is_none() && adjusted.parts.get(*path).is_none_or(|p| p.bytes.is_some())
            })
            .map(|(path, _)| path.clone())
            .collect()
    }

    /// The sheets (their `sheetId`) with pictures, shapes or charts.
    pub fn drawn_sheets(&self) -> BTreeSet<u32> {
        let drawing = |part: &KeptPart| {
            part.content_type
                .as_deref()
                .is_some_and(|t| matches!(PartKind::of(t), PartKind::Drawing))
        };
        self.parts
            .iter()
            .filter(|(_, part)| drawing(part))
            .filter_map(|(path, _)| self.owners.get(path))
            .flatten()
            .copied()
            .collect()
    }

    /// What was kept, moved as `changes` (rows and columns inserted or
    /// deleted, sheets renamed or deleted since the file was opened) move
    /// the workbook: the sheets' elements, their pictures, notes and
    /// tables, the charts' ranges. Parts still in the original file are
    /// read from `source`. What belonged only to deleted sheets, or lost
    /// all its cells, goes.
    pub(crate) fn adjusted(
        &self,
        changes: &[SheetChange],
        source: Option<&Held>,
    ) -> Result<Cow<'_, Kept>, String> {
        if changes.is_empty() || !self.has_parts() {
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
        let mut original = Originals::new(source);
        let paths: Vec<String> = kept.parts.keys().cloned().collect();
        for path in paths {
            let owners = self.owners.get(&path).cloned().unwrap_or_default();
            if !owners.is_empty() && owners.iter().all(|o| removed.contains(o)) {
                dropped.insert(path);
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
                    (PartKind::Drawing, SheetChange::Sorted { sheet_id, .. }) => {
                        owners.contains(sheet_id)
                    }
                    (_, SheetChange::Sorted { .. }) => false,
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
            let bytes = match &part.bytes {
                Some(bytes) => bytes.clone(),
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
                    (PartKind::Drawing, SheetChange::Lines { shift, .. }) => {
                        shift::drawing(&text, shift)
                    }
                    (PartKind::Drawing, SheetChange::Sorted { rows, .. }) => {
                        shift::sorted_drawing(&text, rows)
                    }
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
                part.bytes = Some(text.into_bytes());
            }
        }
        if dropped.is_empty() {
            return Ok(Cow::Owned(kept));
        }
        for path in &dropped {
            kept.parts.remove(path);
            kept.parts.remove(&xml::rels_path(path));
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
        let mut original = Originals::new(source);
        for (name, part) in &self.parts {
            if let Some(bytes) = part.bytes.as_deref().or_else(|| original.held(name)) {
                zip.add(name, bytes, !is_compressed(name)).map_err(io)?;
                continue;
            }
            let archive = original.archive()?;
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
                let bytes = read_bytes(archive, name)
                    .ok_or_else(|| format!("{name} couldn't be read from the original file"))?;
                zip.add(name, &bytes, !is_compressed(name)).map_err(io)?;
            }
        }
        zip.finish().map_err(io)
    }
}

/// The parts as they were in the file the workbook was opened from.
struct Originals<'h> {
    source: Option<&'h Held>,
    archive: Option<ZipArchive<&'h std::fs::File>>,
}

impl<'h> Originals<'h> {
    fn new(source: Option<&'h Held>) -> Self {
        Originals {
            source,
            archive: None,
        }
    }

    /// A part the held file no longer has as it was.
    fn held(&self, path: &str) -> Option<&'h [u8]> {
        Some(self.source?.originals.get(path)?.as_slice())
    }

    fn archive(&mut self) -> Result<&mut ZipArchive<&'h std::fs::File>, String> {
        match &mut self.archive {
            Some(archive) => Ok(archive),
            empty => {
                let held = self.source.ok_or("the original file isn't open any more")?;
                Ok(empty.insert(ZipArchive::new(&held.file).map_err(|e| e.to_string())?))
            }
        }
    }

    fn read(&mut self, path: &str) -> Result<Vec<u8>, String> {
        if let Some(bytes) = self.held(path) {
            return Ok(bytes.to_vec());
        }
        read_bytes(self.archive()?, path)
            .ok_or_else(|| format!("{path} couldn't be read from the original file"))
    }
}

impl Held {
    /// The parts at `paths` as they were opened, but those already held.
    pub(crate) fn originals_of(
        &self,
        paths: Vec<String>,
    ) -> Result<Vec<(String, Vec<u8>)>, String> {
        let mut original = Originals::new(Some(self));
        paths
            .into_iter()
            .filter(|path| !self.originals.contains_key(path))
            .map(|path| {
                let bytes = original.read(&path)?;
                Ok((path, bytes))
            })
            .collect()
    }
}

/// The kinds of kept parts that follow structure changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PartKind {
    Drawing,
    Vml,
    Notes,
    Table,
    Chart,
    Other,
}

impl PartKind {
    fn of(content_type: &str) -> Self {
        match content_type {
            "application/vnd.openxmlformats-officedocument.drawing+xml" => PartKind::Drawing,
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
            if names.len() > 1 && names.last().is_some_and(|n| n == "tabColor") {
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
        // `tabColor` comes first in `<sheetPr>`.
        let Some(gt) = text.find('>') else {
            return;
        };
        if text[..gt].ends_with('/') {
            let name_end = text[1..]
                .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
                .map_or(gt, |i| i + 1);
            let name = text[1..name_end].to_owned();
            text = format!("{}>{tab}</{name}>", &text[..gt - 1]);
        } else {
            text.insert_str(gt + 1, &tab);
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
fn encode_target(path: &str) -> String {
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
        let sheet = r#"<?xml version="1.0"?><worksheet xmlns="m" xmlns:r="rel"><dimension ref="A1"/><sheetViews/><sheetData/><mergeCells/><hyperlinks/></worksheet>"#;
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
                r#"<?xml version="1.0"?><worksheet xmlns="m" xmlns:r="rel" xmlns:x14ac="ac" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" mc:Ignorable="x14ac"><sheetPr><tabColor rgb="FFFF0000"/></sheetPr><dimension ref="A1"/><sheetViews/><sheetData/><autoFilter ref="A1:B2"/><mergeCells/><phoneticPr fontId="1"/><hyperlinks/><drawing r:id="fs1"/><extLst><ext uri="x"/></extLst></worksheet>"#
            )
        );
    }
}
