//! What IronCalc drops from an .xlsx file, kept aside when it is opened and
//! put back when it is saved.
//!
//! IronCalc's exporter writes each sheet's cells, sizes, frozen panes,
//! merged cells, conditional formats and hyperlinks, and nothing else.
//! [`Kept::read`] takes from the original file each sheet's other elements
//! (drawings with their images and charts, comments, data validation,
//! AutoFilter, print setup, tables, protection, tab color, sparklines, …)
//! with the parts they point at, and [`Kept::merge_into`] puts them into
//! what IronCalc wrote, in the order the file format wants. What can't be
//! kept this way (PivotTables, macros, links to other workbooks, outlines,
//! some cell formatting) is listed in [`Kept::lost`] so the app can warn
//! before saving.
//!
//! The kept elements are positional (cell ranges, anchors): they stay
//! right while rows and columns can't be inserted or deleted (M6 must
//! adjust them, or warn).

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::io::{Cursor, Read, Write};

use quick_xml::Reader;
use quick_xml::events::Event;
use zip::ZipArchive;
use zip::write::{SimpleFileOptions, ZipWriter};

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

/// The sheet children IronCalc writes itself.
const WRITTEN_BY_ENGINE: [&str; 8] = [
    "dimension",
    "sheetViews",
    "cols",
    "sheetData",
    "mergeCells",
    "conditionalFormatting",
    "hyperlinks",
    "extLst",
];

/// The `extLst` entry IronCalc writes (conditional formats, x14).
const CONDITIONAL_FORMATS_EXT: &str = "{78C0D931-6437-407d-A8EE-F0AAD7539E65}";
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
    bytes: Vec<u8>,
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
    /// what it can't read is listed in [`Kept::lost`].
    pub fn read(bytes: &[u8]) -> Kept {
        let mut kept = Kept::default();
        let mut zip = match ZipArchive::new(Cursor::new(bytes)) {
            Ok(zip) => zip,
            Err(err) => {
                log::warn!("not a zip file: {err}");
                kept.lose(UNREADABLE);
                return kept;
            }
        };
        if let Err(err) = kept.read_package(&mut zip) {
            log::warn!("could not read the package: {err}");
            kept.lose(UNREADABLE);
        }
        kept
    }

    fn read_package<R: Read + std::io::Seek>(
        &mut self,
        zip: &mut ZipArchive<R>,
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
        self.copy_parts(zip, &types, queue);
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
        let text = read_text(zip, path).ok_or("missing or not UTF-8")?;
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
                    if uri == CONDITIONAL_FORMATS_EXT || SLICER_EXTS.contains(&uri.as_str()) {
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
    ) {
        while let Some(path) = queue.pop_front() {
            if self.parts.contains_key(&path) {
                continue;
            }
            if written_by_engine(&path) {
                self.lose(OBJECTS);
                continue;
            }
            let (Some(bytes), Some(content_type)) = (read_bytes(zip, &path), types.of(&path))
            else {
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
                        queue.push_back(target);
                    }
                }
            }
            self.parts.insert(
                rels_path,
                KeptPart {
                    bytes: rels_bytes,
                    content_type: None,
                },
            );
        }
    }

    /// Cell formatting IronCalc can't hold (engine-gaps.md #5) and rich
    /// text inside cells.
    fn check_formatting<R: Read + std::io::Seek>(
        &mut self,
        zip: &mut ZipArchive<R>,
        workbook_dir: &str,
        workbook_rels: &[Rel],
    ) {
        let part = |kind: &str| {
            workbook_rels
                .iter()
                .find(|r| r.kind() == kind)
                .and_then(|r| xml::resolve(workbook_dir, &r.target))
        };
        if let Some(path) = part("sharedStrings")
            && let Some(text) = read_text(zip, &path)
            && (text.contains("<r>") || text.contains("<r "))
        {
            self.lose("Text with mixed formatting inside a cell (it keeps one format)");
        }
        let Some(text) = part("styles").and_then(|p| read_text(zip, &p)) else {
            return;
        };
        let mut found = BTreeSet::new();
        let mut reader = Reader::from_str(&text);
        let mut section = String::new();
        while let Ok(event) = reader.read_event() {
            match event {
                Event::Start(tag) | Event::Empty(tag) => {
                    let name = xml::local(tag.name().0).to_owned();
                    if matches!(
                        name.as_str(),
                        "fonts" | "fills" | "cellXfs" | "dxfs" | "cellStyleXfs"
                    ) {
                        section = name.clone();
                    }
                    if !matches!(section.as_str(), "fonts" | "fills" | "cellXfs") {
                        continue;
                    }
                    let a = xml::attrs(&tag);
                    match name.as_str() {
                        "gradientFill" => {
                            found.insert("gradient fills");
                        }
                        "patternFill" => {
                            if !matches!(
                                xml::attr(&a, "patternType"),
                                None | Some("none" | "solid" | "gray125")
                            ) {
                                found.insert("pattern fills");
                            }
                        }
                        "alignment" => {
                            let set = |k: &str| xml::attr(&a, k).is_some_and(|v| v != "0");
                            if set("textRotation") {
                                found.insert("rotated text");
                            }
                            if set("indent") {
                                found.insert("indents");
                            }
                            if matches!(xml::attr(&a, "shrinkToFit"), Some("1" | "true")) {
                                found.insert("shrink to fit");
                            }
                        }
                        "sz" if section == "fonts" => {
                            if xml::attr(&a, "val")
                                .and_then(|v| v.parse::<f64>().ok())
                                .is_some_and(|v| v.fract() != 0.0)
                            {
                                found.insert("half-point font sizes");
                            }
                        }
                        "vertAlign" if section == "fonts" => {
                            if !matches!(xml::attr(&a, "val"), Some("baseline")) {
                                found.insert("superscript and subscript");
                            }
                        }
                        "u" if section == "fonts" => {
                            if matches!(
                                xml::attr(&a, "val"),
                                Some("double" | "doubleAccounting" | "singleAccounting")
                            ) {
                                found.insert("double and accounting underlines");
                            }
                        }
                        _ => {}
                    }
                }
                Event::End(tag) => {
                    if xml::local(tag.name().0) == section {
                        section.clear();
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
        if !found.is_empty() {
            let list: Vec<&str> = found.into_iter().collect();
            self.lose(format!("Some cell formatting ({})", list.join(", ")));
        }
    }

    /// Puts what was kept into `xlsx`, the bytes IronCalc wrote, and turns
    /// IronCalc's own error values into ones Excel knows (Excel refuses a
    /// file with `#CIRC!` in it).
    pub fn merge_into(&self, xlsx: Vec<u8>) -> Result<Vec<u8>, String> {
        let mut src = ZipArchive::new(Cursor::new(xlsx.as_slice())).map_err(|e| e.to_string())?;
        let text = |src: &mut ZipArchive<Cursor<&[u8]>>, path: &str| {
            read_text(src, path).ok_or_else(|| format!("the engine wrote no {path}"))
        };
        let mut types = ContentTypes::parse(&text(&mut src, "[Content_Types].xml")?)?;
        let workbook_xml = text(&mut src, "xl/workbook.xml")?;
        let info = read_workbook(&workbook_xml)?;
        let mut workbook_rels = xml::rels(&text(&mut src, "xl/_rels/workbook.xml.rels")?)?;
        let mut replaced: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let mut errors_fixed = false;
        for entry in &info.sheets {
            let kept = self.sheets.get(&entry.sheet_id);
            let Some(path) = workbook_rels
                .iter()
                .find(|r| r.id == entry.rel_id)
                .and_then(|r| xml::resolve("xl", &r.target))
            else {
                continue;
            };
            let mut sheet_xml = text(&mut src, &path)?;
            let fixed = fix_error_values(&sheet_xml);
            if let Some(fixed) = fixed {
                sheet_xml = fixed;
                errors_fixed = true;
            } else if kept.is_none() {
                continue;
            }
            let Some(kept) = kept else {
                replaced.insert(path, sheet_xml.into_bytes());
                continue;
            };
            replaced.insert(path.clone(), splice(&sheet_xml, kept)?.into_bytes());
            if !kept.rels.is_empty() {
                let rels_path = xml::rels_path(&path);
                let mut rels = match read_text(&mut src, &rels_path) {
                    Some(t) => xml::rels(&t)?,
                    None => Vec::new(),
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
                replaced.insert(rels_path, xml::rels_xml(&rels).into_bytes());
            }
        }
        // IronCalc writes texts as `<t>..</t>`: without `xml:space`, Excel
        // drops their leading and trailing spaces and line breaks.
        if let Some(strings) = read_text(&mut src, "xl/sharedStrings.xml")
            && strings.contains("<si><t>")
        {
            let kept_spaces = strings.replace("<si><t>", "<si><t xml:space=\"preserve\">");
            replaced.insert("xl/sharedStrings.xml".to_owned(), kept_spaces.into_bytes());
        }
        let mut workbook_out = workbook_xml.clone();
        if errors_fixed {
            // Excel recalculates on opening, so it shows its own values for
            // the cells whose errors were replaced.
            workbook_out = workbook_out.replacen("<calcPr/>", "<calcPr fullCalcOnLoad=\"1\"/>", 1);
        }
        if !self.external_refs.is_empty() {
            // After `<sheets>`, in the original order (`CT_Workbook`).
            let refs: String = self
                .external_refs
                .iter()
                .map(|id| format!("<externalReference r:id=\"{}\"/>", xml::escape(id)))
                .collect();
            let block = format!("</sheets><externalReferences>{refs}</externalReferences>");
            if !workbook_out.contains("</sheets>") {
                return Err("the engine wrote no sheet list".to_owned());
            }
            workbook_out = workbook_out.replacen("</sheets>", &block, 1);
        }
        if workbook_out != workbook_xml {
            replaced.insert("xl/workbook.xml".to_owned(), workbook_out.into_bytes());
        }
        if !self.workbook_rels.is_empty() {
            workbook_rels.extend(self.workbook_rels.iter().cloned());
            replaced.insert(
                "xl/_rels/workbook.xml.rels".to_owned(),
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
            replaced.insert(
                "[Content_Types].xml".to_owned(),
                types.to_xml().into_bytes(),
            );
        }
        if replaced.is_empty() {
            drop(src);
            return Ok(xlsx);
        }

        let mut out = ZipWriter::new(Cursor::new(Vec::with_capacity(xlsx.len() + 4096)));
        // The rewritten parts are whole sheets: deflate level 3 is about
        // three times as fast as the default (6) for sheets about 17%
        // bigger (50 MB test file: 3 s instead of 10 s; level 1 nearly
        // doubles the size). Speed first, as AGENTS.md asks.
        let options = SimpleFileOptions::default().compression_level(Some(3));
        let zip_err = |e: zip::result::ZipError| e.to_string();
        for i in 0..src.len() {
            let file = src.by_index(i).map_err(zip_err)?;
            let name = file.name().map_err(zip_err)?.into_owned();
            if let Some(bytes) = replaced.remove(&name) {
                drop(file);
                out.start_file(name, options).map_err(zip_err)?;
                out.write_all(&bytes).map_err(|e| e.to_string())?;
            } else if self.parts.contains_key(&name) {
                // Ours replaces it (never expected: paths are checked).
                continue;
            } else {
                out.raw_copy_file(file).map_err(zip_err)?;
            }
        }
        for (name, bytes) in replaced {
            out.start_file(name, options).map_err(zip_err)?;
            out.write_all(&bytes).map_err(|e| e.to_string())?;
        }
        // Pictures are compressed already: deflating them again costs time
        // for nothing (a workbook of 1,563 PNGs: 6.7 s).
        let stored =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, part) in &self.parts {
            let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
            let compressed = matches!(
                ext.as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "wdp"
            );
            out.start_file(name.clone(), if compressed { stored } else { options })
                .map_err(zip_err)?;
            out.write_all(&part.bytes).map_err(|e| e.to_string())?;
        }
        Ok(out.finish().map_err(zip_err)?.into_inner())
    }
}

/// IronCalc's error values Excel doesn't know, and what a saved cell holds
/// instead: a circular reference shows 0 in Excel (its last value, 0 when
/// it never had one); the others become `#N/A` (Excel recalculates the
/// file on opening anyway).
const ENGINE_ERRORS: [(&str, Option<&str>); 3] = [
    ("#CIRC!", None),
    ("#ERROR!", Some("#N/A")),
    ("#N/IMPL", Some("#N/A")),
];

/// `sheet` with IronCalc's own error values replaced (`None`: there were
/// none). Cells look like `<c r="A1" t="e"><f>B1</f><v>#CIRC!</v></c>`.
fn fix_error_values(sheet: &str) -> Option<String> {
    if !ENGINE_ERRORS.iter().any(|(e, _)| sheet.contains(e)) {
        return None;
    }
    // (where the value starts, the error, its replacement)
    let mut hits: Vec<(usize, &str, Option<&str>)> = Vec::new();
    for (error, instead) in ENGINE_ERRORS {
        let value = format!("<v>{error}</v>");
        hits.extend(
            sheet
                .match_indices(&value)
                .map(|(at, _)| (at, error, instead)),
        );
    }
    hits.sort_by_key(|h| h.0);
    let mut out = String::with_capacity(sheet.len());
    let mut done = 0;
    for (at, error, instead) in hits {
        match instead {
            Some(instead) => {
                out.push_str(&sheet[done..at]);
                out.push_str(&format!("<v>{instead}</v>"));
            }
            None => {
                // A number now: the cell's `t="e"` goes too.
                let cell = sheet[..at].rfind("<c ").filter(|&c| c >= done);
                match cell.and_then(|c| sheet[c..at].find('>').map(|gt| (c, c + gt))) {
                    Some((c, gt)) => {
                        out.push_str(&sheet[done..c]);
                        out.push_str(&sheet[c..gt].replace(" t=\"e\"", ""));
                        out.push_str(&sheet[gt..at]);
                    }
                    None => out.push_str(&sheet[done..at]),
                }
                out.push_str("<v>0</v>");
            }
        }
        done = at + format!("<v>{error}</v>").len();
    }
    out.push_str(&sheet[done..]);
    Some(out)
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
    fn engine_errors_become_excel_values() {
        let sheet = r#"<sheetData><row r="1"><c r="A1" s="2" t="e"><f>B1+1</f><v>#CIRC!</v></c><c r="B1" t="e"><f>X()</f><v>#N/IMPL</v></c><c r="C1" t="e"><v>#DIV/0!</v></c><c r="D1" t="s"><v>0</v></c></row></sheetData>"#;
        assert_eq!(
            fix_error_values(sheet).as_deref(),
            Some(
                r#"<sheetData><row r="1"><c r="A1" s="2"><f>B1+1</f><v>0</v></c><c r="B1" t="e"><f>X()</f><v>#N/A</v></c><c r="C1" t="e"><v>#DIV/0!</v></c><c r="D1" t="s"><v>0</v></c></row></sheetData>"#
            )
        );
        assert_eq!(
            fix_error_values("<c r=\"A1\" t=\"e\"><v>#REF!</v></c>"),
            None
        );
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
                        .position(|n| *n == "dataValidations")
                        .unwrap_or(0),
                    "<dataValidations/>".to_owned(),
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
                r#"<?xml version="1.0"?><worksheet xmlns="m" xmlns:r="rel" xmlns:x14ac="ac" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" mc:Ignorable="x14ac"><sheetPr><tabColor rgb="FFFF0000"/></sheetPr><dimension ref="A1"/><sheetViews/><sheetData/><autoFilter ref="A1:B2"/><mergeCells/><dataValidations/><hyperlinks/><drawing r:id="fs1"/><extLst><ext uri="x"/></extLst></worksheet>"#
            )
        );
    }
}
