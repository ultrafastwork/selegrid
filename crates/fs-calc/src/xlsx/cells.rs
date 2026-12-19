//! Reads a block of a sheet's `<row>`s (a worker's share of `sheetData`)
//! into cells, as IronCalc's importer would (`import/sheet_data.rs` and
//! `get_cell_from_excel` in `import/worksheets.rs`, ironcalc 0.9.1). What
//! depends on the cells before the block (the shared formulas' numbering,
//! strings added to the shared strings, cells an array formula covers) is
//! left for [`super::assemble`], which takes the blocks in order.
//!
//! Also reads the shared strings part, as IronCalc does.

use std::collections::HashMap;

use ironcalc::base::expressions::parser::Parser;
use ironcalc::base::expressions::parser::static_analysis::add_implicit_intersection;
use ironcalc::base::expressions::parser::stringify::{
    to_excel_array_formula_string, to_excel_string, to_rc_format,
};
use ironcalc::base::expressions::token::{Error, get_error_by_english_name};
use ironcalc::base::expressions::types::CellReferenceRC;
use ironcalc::base::expressions::utils::{
    is_valid_column_number, is_valid_row, parse_reference_a1,
};
use ironcalc::base::types::{ArrayKind, Cell, FormulaValue, Row};

use super::xml::{self, Tok, Tokens, attr_value, attrs, decode_xlsx_escapes, unescape_into};

/// IronCalc's height of a row whose `ht` can't be read.
const DEFAULT_ROW_HEIGHT: f64 = 14.5;

/// A cell as the block reader leaves it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Draft {
    /// Final.
    Fixed(Cell),
    /// A value (number, boolean, error) that becomes a spill cell if an
    /// array formula before it covers it.
    Spillable(Cell),
    /// A text (`t="str"` or `t="inlineStr"`) to look up in the shared
    /// strings; `spillable` for `str`, which an array formula can cover.
    Text {
        text: u32,
        style: i32,
        spillable: bool,
    },
    /// A formula: `cell` gets its formula index from `event`.
    Formula { event: Event, cell: Cell },
}

/// What a formula cell tells the shared-formula bookkeeping.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Event {
    /// A formula of its own (`rc`: index in [`Block::formulas`]).
    Normal { rc: u32 },
    /// The first cell of an array formula and the cells it covers.
    Array {
        rc: u32,
        range: (i32, i32, i32, i32),
    },
    /// The cell holding a shared formula (`<f t="shared" ref=.. si=..>`):
    /// its text as written and its range, kept to write it back so.
    SharedAnchor {
        si: i32,
        rc: u32,
        text: u32,
        range: Option<(i32, i32, i32, i32)>,
    },
    /// A cell using a shared formula (`<f t="shared" si=../>`).
    SharedChild { si: i32 },
}

/// One `<row>`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RowOut {
    pub index: i32,
    /// Its cells: `Block::cells[start..end]`.
    pub start: u32,
    pub end: u32,
}

/// What a block of rows holds.
#[derive(Debug, Default)]
pub(crate) struct Block {
    pub rows: Vec<RowOut>,
    /// The rows with a height, style or flag, in file order.
    pub row_styles: Vec<Row>,
    /// (row and column of the cell's own reference, cell).
    pub cells: Vec<(i32, i32, Draft)>,
    /// Formulas in IronCalc's R1C1 form, each once.
    pub formulas: Vec<String>,
    /// Texts for the shared strings, and texts of shared formulas.
    pub texts: Vec<String>,
    /// Formulas whose text in the file differs from what IronCalc writes
    /// for them: (row, column, text as written).
    pub originals: Vec<(i32, i32, String)>,
}

/// What a worker needs to read a sheet's cells.
pub(crate) struct SheetContext {
    pub name: String,
    pub parser: Parser<'static>,
    /// Keep formula texts that IronCalc would write differently.
    pub keep_texts: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tag {
    Row,
    Cell,
    Value,
    Formula,
    InlineString,
    Text,
    Other,
}

fn tag_of(name: &[u8]) -> Tag {
    match name {
        b"row" => Tag::Row,
        b"c" => Tag::Cell,
        b"v" => Tag::Value,
        b"f" => Tag::Formula,
        b"is" => Tag::InlineString,
        b"t" => Tag::Text,
        _ => Tag::Other,
    }
}

#[derive(Default)]
struct FormulaXml {
    kind: Option<String>,
    reference: Option<String>,
    shared_index: Option<String>,
    calculate_always: bool,
    text: Option<String>,
    has_elements: bool,
}

#[derive(Default)]
struct CellXml {
    reference: String,
    style: i32,
    cell_type: Option<String>,
    is_dynamic_array: bool,
    value_metadata: Option<String>,
    value: Option<String>,
    rich_text: Option<String>,
    formula: Option<FormulaXml>,
}

struct Reader<'c> {
    ctx: &'c mut SheetContext,
    out: Block,
    formula_ids: HashMap<String, u32>,
    stack: Vec<Tag>,
    row: Option<(Option<i32>, u32)>,
    cell: Option<CellXml>,
}

fn xml_err(what: impl Into<String>) -> String {
    what.into()
}

/// The row and column of a cell reference (`B12`), as IronCalc reads it.
pub(crate) fn parse_cell_reference(cell: &str) -> Result<(i32, i32), String> {
    let bytes = cell.as_bytes();
    let letters = bytes.iter().take_while(|b| b.is_ascii_uppercase()).count();
    let digits = &bytes[letters..];
    if (1..=3).contains(&letters)
        && (1..=7).contains(&digits.len())
        && digits[0] != b'0'
        && digits.iter().all(u8::is_ascii_digit)
    {
        let column = bytes[..letters]
            .iter()
            .fold(0, |c, b| c * 26 + i32::from(b - b'A' + 1));
        let row = digits.iter().fold(0, |r, b| r * 10 + i32::from(b - b'0'));
        if is_valid_column_number(column) && is_valid_row(row) {
            return Ok((row, column));
        }
    }
    match parse_reference_a1(cell) {
        Some(r) => Ok((r.row, r.column)),
        None => Err(format!("Invalid cell reference: '{cell}'")),
    }
}

/// `A1:B2` (or `A1`) as (row1, column1, row2, column2).
pub(crate) fn parse_range(range: &str) -> Result<(i32, i32, i32, i32), String> {
    let parts: Vec<&str> = range.split(':').collect();
    let bad = || format!("Invalid range: '{range}'");
    match parts.as_slice() {
        [one] => {
            let r = parse_reference_a1(one).ok_or_else(bad)?;
            Ok((r.row, r.column, r.row, r.column))
        }
        [a, b] => match (parse_reference_a1(a), parse_reference_a1(b)) {
            (Some(l), Some(r)) => Ok((l.row, l.column, r.row, r.column)),
            _ => Err(bad()),
        },
        _ => Err(bad()),
    }
}

fn parse_cell_number(value: Option<&str>) -> f64 {
    value
        .unwrap_or("0")
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .unwrap_or(0.0)
}

fn parse_bool(value: &str) -> bool {
    // IronCalc's `parse_bool_with_default`: "1"/"true" are true.
    matches!(value, "1" | "true")
}

impl Reader<'_> {
    fn text_id(&mut self, text: String) -> u32 {
        self.out.texts.push(text);
        u32::try_from(self.out.texts.len() - 1).unwrap_or(u32::MAX)
    }

    fn formula_id(&mut self, rc: String) -> u32 {
        if let Some(id) = self.formula_ids.get(&rc) {
            return *id;
        }
        let id = u32::try_from(self.out.formulas.len()).unwrap_or(u32::MAX);
        self.formula_ids.insert(rc.clone(), id);
        self.out.formulas.push(rc);
        id
    }

    fn open(&mut self, tag: Tag, raw_attrs: &[u8]) -> Result<(), String> {
        if self.stack.last() == Some(&Tag::Formula)
            && let Some(f) = self.cell.as_mut().and_then(|c| c.formula.as_mut())
        {
            f.has_elements = true;
        }
        match tag {
            Tag::Row => self.start_row(raw_attrs)?,
            Tag::Cell => self.start_cell(raw_attrs)?,
            Tag::Value => {
                if let Some(cell) = self.cell.as_mut() {
                    cell.value = Some(String::new());
                }
            }
            Tag::Formula => {
                if let Some(cell) = self.cell.as_mut() {
                    let mut f = FormulaXml::default();
                    for (key, value) in attrs(raw_attrs) {
                        let value = attr_value(value)?;
                        match key {
                            b"t" => f.kind = Some(value.into_owned()),
                            b"ref" => f.reference = Some(value.into_owned()),
                            b"si" => f.shared_index = Some(value.into_owned()),
                            b"ca" => f.calculate_always = value == "1",
                            _ => {}
                        }
                    }
                    cell.formula = Some(f);
                }
            }
            Tag::InlineString => {
                if let Some(cell) = self.cell.as_mut() {
                    cell.rich_text = Some(String::new());
                }
            }
            Tag::Text | Tag::Other => {}
        }
        Ok(())
    }

    fn close(&mut self, tag: Tag) -> Result<(), String> {
        match tag {
            Tag::Row => self.end_row(),
            Tag::Cell => self.end_cell(),
            _ => Ok(()),
        }
    }

    fn text(&mut self, raw: &[u8], cdata: bool) -> Result<(), String> {
        let Some(cell) = self.cell.as_mut() else {
            return Ok(());
        };
        let target = match self.stack.last() {
            Some(Tag::Value) => cell.value.as_mut(),
            Some(Tag::Formula) => cell
                .formula
                .as_mut()
                .map(|f| f.text.get_or_insert_with(String::new)),
            Some(Tag::Text) if self.stack.contains(&Tag::InlineString) => cell.rich_text.as_mut(),
            _ => None,
        };
        if let Some(target) = target {
            if cdata {
                push_cdata(raw, target)?;
            } else {
                unescape_into(raw, target)?;
            }
        }
        Ok(())
    }

    fn start_row(&mut self, raw_attrs: &[u8]) -> Result<(), String> {
        let mut index = None;
        let mut height = DEFAULT_ROW_HEIGHT;
        let mut has_height = false;
        let mut custom_height = false;
        let mut style = 0;
        let mut custom_format = false;
        let mut hidden = false;
        for (key, value) in attrs(raw_attrs) {
            let value = attr_value(value)?;
            match key {
                b"r" => {
                    index = Some(
                        value
                            .parse::<i32>()
                            .map_err(|e| format!("Error parsing int: {e}"))?,
                    );
                }
                b"ht" => {
                    has_height = true;
                    height = value.parse::<f64>().unwrap_or(DEFAULT_ROW_HEIGHT);
                }
                b"customHeight" => custom_height = parse_bool(&value),
                b"s" => style = value.parse::<i32>().unwrap_or(0),
                b"customFormat" => custom_format = parse_bool(&value),
                b"hidden" => hidden = parse_bool(&value),
                _ => {}
            }
        }
        if let Some(r) = index
            && (custom_height || custom_format || style != 0 || has_height || hidden)
        {
            self.out.row_styles.push(Row {
                r,
                height,
                s: style,
                custom_height,
                custom_format,
                hidden,
            });
        }
        let start = u32::try_from(self.out.cells.len()).unwrap_or(u32::MAX);
        self.row = Some((index, start));
        Ok(())
    }

    fn end_row(&mut self) -> Result<(), String> {
        let Some((index, start)) = self.row.take() else {
            return Ok(());
        };
        let index = index.ok_or_else(|| xml_err("Row without a row index (r attribute)"))?;
        let end = u32::try_from(self.out.cells.len()).unwrap_or(u32::MAX);
        self.out.rows.push(RowOut { index, start, end });
        Ok(())
    }

    fn start_cell(&mut self, raw_attrs: &[u8]) -> Result<(), String> {
        let mut cell = CellXml::default();
        let mut has_reference = false;
        for (key, value) in attrs(raw_attrs) {
            let value = attr_value(value)?;
            match key {
                b"r" => {
                    has_reference = true;
                    cell.reference = value.into_owned();
                }
                b"s" => cell.style = value.parse::<i32>().unwrap_or(0),
                b"t" => cell.cell_type = Some(value.into_owned()),
                b"cm" => cell.is_dynamic_array = value == "1",
                b"vm" => cell.value_metadata = Some(value.into_owned()),
                _ => {}
            }
        }
        if !has_reference {
            return Err(xml_err("Missing \"r\" XML attribute"));
        }
        self.cell = Some(cell);
        Ok(())
    }

    fn end_cell(&mut self) -> Result<(), String> {
        let Some(cell) = self.cell.take() else {
            return Ok(());
        };
        let Some(row) = self.row.as_mut() else {
            return Err(xml_err("Cell outside of a row"));
        };
        let (r_index, column) = parse_cell_reference(&cell.reference)?;
        if row.0.is_none() {
            row.0 = Some(r_index);
        }
        let cell_type = match cell.cell_type.as_deref() {
            Some(t) => t,
            None if cell.value.is_none() => "empty",
            None => "n",
        };
        let mut event = None;
        let mut array = None;
        if let Some(formula) = cell.formula {
            let mut kind = formula.kind.as_deref().unwrap_or("normal");
            if kind == "normal"
                && formula.calculate_always
                && formula.text.is_none()
                && !formula.has_elements
            {
                kind = "hint-volatile";
            }
            let text = formula.text.unwrap_or_default();
            match kind {
                "shared" => {
                    let si = formula
                        .shared_index
                        .ok_or_else(|| xml_err("Missing \"si\" XML attribute"))?
                        .parse::<i32>()
                        .map_err(|e| format!("Error parsing int: {e}"))?;
                    event = Some(match formula.reference {
                        Some(reference) => {
                            let (rc, _) = self.convert(&text, r_index, column, false);
                            let rc = self.formula_id(rc);
                            let range = parse_range(&reference).ok();
                            let text = self.text_id(text);
                            Event::SharedAnchor {
                                si,
                                rc,
                                text,
                                range,
                            }
                        }
                        None => Event::SharedChild { si },
                    });
                }
                "dataTable" => {
                    return Err("Not implemented: data table formulas".to_owned());
                }
                "array" => {
                    let reference = formula
                        .reference
                        .ok_or_else(|| xml_err("Array formulas must have a ref attribute"))?;
                    let range = parse_range(&reference)
                        .map_err(|_| format!("Invalid range: {reference}"))?;
                    let (row1, column1, row2, column2) = range;
                    if row1 != r_index || column1 != column {
                        return Err(xml_err(
                            "The first cell of the range of an array formula must be the anchor cell",
                        ));
                    }
                    let size = (column2 - column1 + 1, row2 - row1 + 1);
                    array = Some(if cell.is_dynamic_array {
                        (ArrayKind::Dynamic, size)
                    } else {
                        (ArrayKind::Cse, size)
                    });
                    let (rc, written) = self.convert(&text, r_index, column, true);
                    if written.is_some_and(|w| w != text) {
                        self.out.originals.push((r_index, column, text));
                    }
                    let rc = self.formula_id(rc);
                    event = Some(Event::Array { rc, range });
                }
                "normal" => {
                    let (rc, written) = self.convert(&text, r_index, column, false);
                    if written.is_some_and(|w| w != text) {
                        self.out.originals.push((r_index, column, text));
                    }
                    let rc = self.formula_id(rc);
                    event = Some(Event::Normal { rc });
                }
                "hint-volatile" => {}
                other => return Err(format!("Invalid formula type {other:?}.")),
            }
        }
        let style = cell.style;
        let value = cell.value.as_deref();
        let draft = match event {
            None => match cell_type {
                "b" => Draft::Spillable(Cell::BooleanCell {
                    v: value == Some("1"),
                    s: style,
                }),
                "n" => Draft::Spillable(Cell::NumberCell {
                    v: parse_cell_number(value),
                    s: style,
                }),
                "e" => Draft::Spillable(Cell::ErrorCell {
                    ei: error_of(value, cell.value_metadata.as_deref()),
                    s: style,
                }),
                "s" => Draft::Fixed(Cell::SharedString {
                    si: value.unwrap_or("0").parse::<i32>().unwrap_or(0),
                    s: style,
                }),
                "str" => {
                    let text = decode_xlsx_escapes(value.unwrap_or(""));
                    Draft::Text {
                        text: self.text_id(text),
                        style,
                        spillable: true,
                    }
                }
                "d" => Draft::Fixed(Cell::ErrorCell {
                    ei: Error::NIMPL,
                    s: style,
                }),
                "inlineStr" => {
                    let text = cell.rich_text.unwrap_or_default();
                    Draft::Text {
                        text: self.text_id(text),
                        style,
                        spillable: false,
                    }
                }
                "empty" => Draft::Fixed(Cell::EmptyCell { s: style }),
                _ => Draft::Fixed(Cell::ErrorCell {
                    ei: Error::ERROR,
                    s: style,
                }),
            },
            Some(event) => {
                let v = match cell_type {
                    "b" => FormulaValue::Boolean(value == Some("1")),
                    "n" => FormulaValue::Number(parse_cell_number(value)),
                    "e" => FormulaValue::new_error(
                        error_of(value, cell.value_metadata.as_deref()),
                        format!("{}!{}", self.ctx.name, cell.reference),
                        value.unwrap_or("#ERROR!").to_owned(),
                    ),
                    "str" => FormulaValue::Text(decode_xlsx_escapes(value.unwrap_or(""))),
                    "inlineStr" => FormulaValue::Text(cell.rich_text.unwrap_or_default()),
                    "s" | "d" => FormulaValue::new_error(
                        Error::NIMPL,
                        format!("{}!{}", self.ctx.name, cell.reference),
                        Error::NIMPL.to_string(),
                    ),
                    _ => FormulaValue::new_error(
                        Error::ERROR,
                        format!("{}!{}", self.ctx.name, cell.reference),
                        Error::ERROR.to_string(),
                    ),
                };
                let cell = match array {
                    Some((kind, r)) => Cell::ArrayFormula {
                        f: -1,
                        s: style,
                        r,
                        kind,
                        v,
                    },
                    None => Cell::CellFormula { f: -1, s: style, v },
                };
                Draft::Formula { event, cell }
            }
        };
        self.out.cells.push((r_index, column, draft));
        Ok(())
    }

    /// The formula in IronCalc's R1C1 form, and (when texts are kept) the
    /// text IronCalc's exporter would write for it.
    fn convert(
        &mut self,
        text: &str,
        row: i32,
        column: i32,
        array: bool,
    ) -> (String, Option<String>) {
        let context = CellReferenceRC {
            sheet: self.ctx.name.clone(),
            row,
            column,
        };
        let mut node = self.ctx.parser.parse(text, &context);
        let written = if self.ctx.keep_texts && array {
            Some(to_excel_array_formula_string(&node, &context))
        } else {
            None
        };
        if !array {
            add_implicit_intersection(&mut node, true);
        }
        let written = if self.ctx.keep_texts && !array {
            Some(to_excel_string(&node, &context))
        } else {
            written
        };
        (to_rc_format(&node), written)
    }
}

/// Excel writes `#SPILL!` and `#CALC!` as `#VALUE!` plus value metadata.
fn error_of(value: Option<&str>, metadata: Option<&str>) -> Error {
    let mut name = value.unwrap_or("#ERROR!");
    if name == "#VALUE!" {
        name = match metadata {
            Some("1") => "#CALC!",
            Some("2") => "#SPILL!",
            _ => name,
        };
    }
    get_error_by_english_name(name).unwrap_or(Error::ERROR)
}

fn push_cdata(raw: &[u8], out: &mut String) -> Result<(), String> {
    let text = std::str::from_utf8(raw).map_err(|_| "bad XML: CDATA isn't UTF-8".to_owned())?;
    if text.contains('\r') {
        out.push_str(&text.replace("\r\n", "\n").replace('\r', "\n"));
    } else {
        out.push_str(text);
    }
    Ok(())
}

/// Reads `rows`, the inside of `sheetData` cut at row boundaries.
pub(crate) fn read_block(rows: &[u8], ctx: &mut SheetContext) -> Result<Block, String> {
    let mut reader = Reader {
        ctx,
        out: Block::default(),
        formula_ids: HashMap::new(),
        stack: Vec::with_capacity(8),
        row: None,
        cell: None,
    };
    let mut tokens = Tokens::new(rows);
    while let Some(tok) = tokens.next()? {
        match tok {
            Tok::Start(name, a) => {
                let tag = tag_of(name);
                reader.open(tag, a)?;
                reader.stack.push(tag);
            }
            Tok::Empty(name, a) => {
                let tag = tag_of(name);
                reader.open(tag, a)?;
                reader.close(tag)?;
            }
            Tok::End(_) => {
                if let Some(tag) = reader.stack.pop() {
                    reader.close(tag)?;
                }
            }
            Tok::Text(raw) => {
                if reader.cell.is_some() {
                    reader.text(raw, false)?;
                }
            }
            Tok::CData(raw) => reader.text(raw, true)?,
        }
    }
    if !reader.stack.is_empty() {
        return Err("bad XML: a row isn't closed".to_owned());
    }
    Ok(reader.out)
}

/// The shared strings part's texts, as IronCalc reads them: each `<si>`'s
/// `<t>` texts (rich-text runs and phonetic ones too), joined.
pub(crate) fn read_shared_strings(xml_text: &[u8]) -> Result<Vec<String>, String> {
    let mut tokens = Tokens::new(xml_text);
    let mut strings = Vec::new();
    // Open elements: whether each is a `<t>`; the `<si>`s being read.
    let mut stack: Vec<bool> = Vec::new();
    let mut open_si: Vec<String> = Vec::new();
    let mut si_depths: Vec<usize> = Vec::new();
    let mut t_text = String::new();
    while let Some(tok) = tokens.next()? {
        match tok {
            Tok::Start(name, _) => {
                if name == b"si" {
                    open_si.push(String::new());
                    si_depths.push(stack.len());
                }
                if name == b"t" {
                    t_text.clear();
                }
                stack.push(name == b"t");
            }
            Tok::Empty(name, _) => {
                if name == b"si" {
                    strings.push(String::new());
                }
            }
            Tok::End(name) => {
                let was_t = stack.pop().unwrap_or(false);
                if was_t && let Some(si) = open_si.last_mut() {
                    si.push_str(&decode_xlsx_escapes(&t_text));
                    t_text.clear();
                }
                if xml::local(name) == b"si" && si_depths.last() == Some(&stack.len()) {
                    si_depths.pop();
                    if let Some(si) = open_si.pop() {
                        // Nested `<si>`s (never written) keep document order.
                        strings.push(si);
                    }
                }
            }
            Tok::Text(raw) => {
                if stack.last() == Some(&true) {
                    unescape_into(raw, &mut t_text)?;
                }
            }
            Tok::CData(raw) => {
                if stack.last() == Some(&true) {
                    push_cdata(raw, &mut t_text)?;
                }
            }
        }
    }
    Ok(strings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironcalc::base::expressions::parser::new_parser_english;

    fn ctx() -> SheetContext {
        SheetContext {
            name: "Sheet1".to_owned(),
            parser: new_parser_english(vec!["Sheet1".to_owned()], Vec::new(), HashMap::new()),
            keep_texts: true,
        }
    }

    #[test]
    fn reads_rows_cells_and_formulas() {
        let xml = r#"<row r="1" ht="30" customHeight="1"><c r="A1" s="2"><v>1.5</v></c><c r="B1" t="s"><v>3</v></c><c r="C1"><f>(A1*2)</f><v>3</v></c><c r="D1" t="str"><v>a_x0001_</v></c></row><row r="2"><c r="A2"><f t="shared" ref="A2:A3" si="0">A1+1</f><v>2.5</v></c></row><row r="3"><c r="A3"><f t="shared" si="0"/><v>3.5</v></c><c r="B3" t="inlineStr"><is><t>x&amp;y</t></is></c></row><row r="4"/>"#;
        let mut c = ctx();
        let block = match read_block(xml.as_bytes(), &mut c) {
            Ok(b) => b,
            Err(e) => panic!("{e}"),
        };
        assert_eq!(block.rows.len(), 4);
        assert_eq!(
            block.rows[3],
            RowOut {
                index: 4,
                start: 7,
                end: 7
            }
        );
        assert_eq!(block.row_styles.len(), 1);
        assert_eq!(block.row_styles[0].height, 30.0);
        assert_eq!(
            block.cells[0],
            (1, 1, Draft::Spillable(Cell::NumberCell { v: 1.5, s: 2 }))
        );
        assert_eq!(
            block.cells[1],
            (1, 2, Draft::Fixed(Cell::SharedString { si: 3, s: 0 }))
        );
        // `(A1*2)` is written back as `A1*2` by IronCalc: the text is kept.
        assert_eq!(block.originals, vec![(1, 3, "(A1*2)".to_owned())]);
        assert!(matches!(
            &block.cells[4].2,
            Draft::Formula {
                event: Event::SharedAnchor {
                    si: 0,
                    range: Some((2, 1, 3, 1)),
                    ..
                },
                ..
            }
        ));
        assert!(matches!(
            &block.cells[5].2,
            Draft::Formula {
                event: Event::SharedChild { si: 0 },
                ..
            }
        ));
        assert_eq!(block.texts[0], "a\u{1}");
        assert_eq!(block.texts.last().map(String::as_str), Some("x&y"));
    }

    #[test]
    fn reads_shared_strings_like_ironcalc() {
        let xml = r#"<sst><si><t>A string</t></si><si><r><t>Hello</t></r><r><rPr><b/></rPr><t xml:space="preserve"> World</t></r></si><si/><si><t>a_x0001_&lt;</t></si></sst>"#;
        assert_eq!(
            read_shared_strings(xml.as_bytes()),
            Ok(vec![
                "A string".to_owned(),
                "Hello World".to_owned(),
                String::new(),
                "a\u{1}<".to_owned()
            ])
        );
    }
}
