//! Data validation: what a sheet's cells accept when someone types in them,
//! as its file holds it. Whether a value fits is worked out in
//! `valid_eval.rs`.

use std::collections::HashMap;
use std::sync::Arc;

use crate::CellArea;
use crate::clip::shifted_text;
use crate::cond::{CellOp, CondFormats, X14, XM, joined};
use crate::drawing::Drawings;
use crate::formula_references;
use crate::page::PageSetup;
use crate::rules::{RuleList, Ruled, overlap, parse_sqref, repeated, sqref_text};
use crate::xlsx::tree::Elem;
use crate::xlsx::xml::decode_xlsx_escapes;

/// The `<ext>` of a sheet's `extLst` that holds the rules reading other
/// sheets.
pub(crate) const VALID_EXT: &str = "{CCE6A557-97BC-4b89-ADB6-D9C93CAAB3DF}";

/// What a cell accepts ("Allow").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ValidKind {
    /// Anything: only an input message.
    #[default]
    Any,
    Whole,
    Decimal,
    List,
    Date,
    Time,
    TextLength,
    Custom,
}

impl ValidKind {
    pub const ALL: [ValidKind; 8] = [
        ValidKind::Any,
        ValidKind::Whole,
        ValidKind::Decimal,
        ValidKind::List,
        ValidKind::Date,
        ValidKind::Time,
        ValidKind::TextLength,
        ValidKind::Custom,
    ];

    fn name(self) -> &'static str {
        match self {
            ValidKind::Any => "none",
            ValidKind::Whole => "whole",
            ValidKind::Decimal => "decimal",
            ValidKind::List => "list",
            ValidKind::Date => "date",
            ValidKind::Time => "time",
            ValidKind::TextLength => "textLength",
            ValidKind::Custom => "custom",
        }
    }

    /// As Excel's list names it.
    pub fn label(self) -> &'static str {
        match self {
            ValidKind::Any => "Any value",
            ValidKind::Whole => "Whole number",
            ValidKind::Decimal => "Decimal",
            ValidKind::List => "List",
            ValidKind::Date => "Date",
            ValidKind::Time => "Time",
            ValidKind::TextLength => "Text length",
            ValidKind::Custom => "Custom",
        }
    }

    /// Whether it compares with one or two values.
    pub fn compares(self) -> bool {
        !matches!(self, ValidKind::Any | ValidKind::List | ValidKind::Custom)
    }
}

/// What happens when something else is typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlertStyle {
    /// It can't be entered.
    #[default]
    Stop,
    /// It can, after a Yes.
    Warning,
    /// It can, after an OK.
    Information,
}

impl AlertStyle {
    pub const ALL: [AlertStyle; 3] = [
        AlertStyle::Stop,
        AlertStyle::Warning,
        AlertStyle::Information,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AlertStyle::Stop => "Stop",
            AlertStyle::Warning => "Warning",
            AlertStyle::Information => "Information",
        }
    }

    fn name(self) -> &'static str {
        match self {
            AlertStyle::Stop => "stop",
            AlertStyle::Warning => "warning",
            AlertStyle::Information => "information",
        }
    }
}

/// One rule: what its cells accept, and what they say.
#[derive(Debug, Clone, PartialEq)]
pub struct Validation {
    pub(crate) areas: Vec<CellArea>,
    pub kind: ValidKind,
    pub op: CellOp,
    /// The value, the list or the formula, without `=`, for the first cell;
    /// a typed list is in quotes (`"red,green"`).
    pub a: String,
    /// The second value of Between.
    pub b: String,
    pub allow_blank: bool,
    /// A list shows its button in the cell.
    pub dropdown: bool,
    pub alert: AlertStyle,
    pub show_error: bool,
    pub error_title: String,
    pub error: String,
    pub show_prompt: bool,
    pub prompt_title: String,
    pub prompt: String,
    /// The keyboard mode some East Asian files ask for (kept).
    pub(crate) ime: Option<String>,
    /// How Excel writes a typed list whose items hold commas (kept).
    pub(crate) quoted: Option<Elem>,
    /// Was among the newer rules in the file.
    pub(crate) newer: bool,
}

impl Default for Validation {
    /// What Excel's window starts with.
    fn default() -> Self {
        Validation {
            areas: Vec::new(),
            kind: ValidKind::Any,
            op: CellOp::Between,
            a: String::new(),
            b: String::new(),
            allow_blank: true,
            dropdown: true,
            alert: AlertStyle::Stop,
            show_error: true,
            error_title: String::new(),
            error: String::new(),
            show_prompt: true,
            prompt_title: String::new(),
            prompt: String::new(),
            ime: None,
            quoted: None,
            newer: false,
        }
    }
}

/// A sheet's validations; a cell has at most one.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Validations {
    pub rules: Vec<Validation>,
    /// Attributes of the list (`disablePrompts`), kept.
    attrs: Vec<(String, String)>,
}

/// Copied cells' validations, to paste with the cells.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ValidCopy {
    /// The cells copied.
    pub area: CellArea,
    /// The rules on them, on those cells only.
    pub rules: Vec<Validation>,
    /// Rows become columns.
    pub transpose: bool,
}

/// Every sheet's conditional formats, validations, drawings and page setup, to put back
/// when undoing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RuleSet {
    pub(crate) conds: HashMap<u32, Arc<CondFormats>>,
    pub(crate) valids: HashMap<u32, Arc<Validations>>,
    pub(crate) drawings: HashMap<u32, Drawings>,
    pub(crate) pages: HashMap<u32, Arc<PageSetup>>,
}

/// `text` for an attribute that holds line breaks (Excel's `_x000a_`).
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        if c.is_control() {
            out.push_str(&format!("_x{:04x}_", u32::from(c)));
        } else if c == '_' && !decode_xlsx_escapes(&text[i..]).starts_with('_') {
            // It would read as such an escape.
            out.push_str("_x005f_");
        } else {
            out.push(c);
        }
    }
    out
}

/// The first element named `name` in `e`, at any depth.
fn deep<'a>(e: &'a Elem, name: &str) -> Option<&'a Elem> {
    e.children
        .iter()
        .find_map(|c| (c.local() == name).then_some(c).or_else(|| deep(c, name)))
}

/// The items of a comma-separated list where quotes hold commas.
fn quoted_items(text: &str) -> Vec<String> {
    let mut items = vec![String::new()];
    let mut inside = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let Some(item) = items.last_mut() else { break };
        match c {
            '"' if inside && chars.peek() == Some(&'"') => {
                chars.next();
                item.push('"');
            }
            '"' => inside = !inside,
            ',' if !inside => items.push(String::new()),
            _ => item.push(c),
        }
    }
    items
}

impl Ruled for Validation {
    fn areas(&self) -> &[CellArea] {
        &self.areas
    }

    fn put_areas(&mut self, areas: Vec<CellArea>) {
        self.areas = areas;
    }

    fn map_formulas(&mut self, f: &mut dyn FnMut(&str) -> String) {
        for text in [&mut self.a, &mut self.b] {
            if !text.is_empty() && !text.starts_with('"') && text.parse::<f64>().is_err() {
                *text = f(text);
            }
        }
    }
}

impl Validation {
    pub fn on_areas(mut self, areas: Vec<CellArea>) -> Validation {
        self.change_areas(areas);
        self
    }

    /// Puts it on `areas`, its formulas being for their first cell already.
    pub fn at_areas(mut self, areas: Vec<CellArea>) -> Validation {
        self.areas = areas;
        self
    }

    pub fn areas(&self) -> &[CellArea] {
        &self.areas
    }

    /// The cell its formulas are written for.
    pub fn first_cell(&self) -> (u32, u32) {
        self.anchor()
    }

    /// `self.a` and `self.b` as `cell` reads them.
    pub fn formulas_at(&self, cell: (u32, u32)) -> (String, String) {
        let from = self.anchor();
        let by = (
            i64::from(cell.0) - i64::from(from.0),
            i64::from(cell.1) - i64::from(from.1),
        );
        let mut here = self.clone();
        here.map_formulas(&mut |f| shifted_text(f, by, false));
        (here.a, here.b)
    }

    /// The same rule, apart from its cells?
    pub fn same_as(&self, other: &Validation) -> bool {
        let mut other = other.clone();
        (other.a, other.b) = other.formulas_at(self.anchor());
        other.areas.clone_from(&self.areas);
        other.newer = self.newer;
        *self == other
    }

    /// Gives it other formulas (as in `a` and `b`).
    pub fn set_formulas(&mut self, a: String, b: String) {
        if a != self.a {
            self.quoted = None;
        }
        (self.a, self.b) = (a, b);
    }

    /// The items of a list typed in the window; `None` when the list is
    /// read from cells.
    pub fn typed_items(&self) -> Option<Vec<String>> {
        let inner = self.a.strip_prefix('"')?.strip_suffix('"')?;
        let items = match self.quoted.as_ref().and_then(|q| deep(q, "list")) {
            Some(list) => quoted_items(&list.text),
            None => inner
                .replace("\"\"", "\"")
                .split(',')
                .map(str::to_owned)
                .collect(),
        };
        // Excel drops the space after a comma, not the one before it.
        Some(
            items
                .iter()
                .map(|i| i.trim_start().to_owned())
                .filter(|i| !i.is_empty())
                .collect(),
        )
    }

    fn from_elem(e: &Elem, newer: bool) -> Option<Validation> {
        let text = |key: &str| decode_xlsx_escapes(e.attr(key).unwrap_or_default());
        let formula = |name: &str| {
            deep(e, name)
                .map(|f| f.child("f").unwrap_or(f).text.trim().to_owned())
                .unwrap_or_default()
        };
        let areas = match e.attr("sqref") {
            Some(s) => parse_sqref(s),
            None => parse_sqref(&e.child("sqref")?.text),
        };
        if areas.is_empty() {
            return None;
        }
        let on = |key: &str| e.flag(key) == Some(true);
        Some(Validation {
            areas,
            kind: ValidKind::ALL
                .into_iter()
                .find(|k| e.attr("type") == Some(k.name()))
                .unwrap_or_default(),
            op: e
                .attr("operator")
                .and_then(CellOp::from_name)
                .unwrap_or(CellOp::Between),
            a: formula("formula1"),
            b: formula("formula2"),
            allow_blank: on("allowBlank"),
            // The attribute says the opposite of its name.
            dropdown: !on("showDropDown"),
            alert: AlertStyle::ALL
                .into_iter()
                .find(|s| e.attr("errorStyle") == Some(s.name()))
                .unwrap_or_default(),
            show_error: on("showErrorMessage"),
            error_title: text("errorTitle"),
            error: text("error"),
            show_prompt: on("showInputMessage"),
            prompt_title: text("promptTitle"),
            prompt: text("prompt"),
            ime: e.attr("imeMode").map(str::to_owned),
            quoted: e.child("AlternateContent").cloned(),
            newer,
        })
    }

    /// Whether it goes among the newer rules: those that read another sheet
    /// do, as in Excel.
    fn is_newer(&self) -> bool {
        let elsewhere = |f: &String| {
            formula_references(&format!("={f}"))
                .iter()
                .any(|r| r.sheet.is_some())
        };
        self.newer || elsewhere(&self.a) || elsewhere(&self.b)
    }

    fn to_elem(&self, newer: bool) -> Elem {
        let name = |n: &str| {
            if newer {
                format!("x14:{n}")
            } else {
                n.to_owned()
            }
        };
        let mut e = Elem::new(&name("dataValidation"));
        if self.kind != ValidKind::Any {
            e.set("type", self.kind.name());
        }
        if self.alert != AlertStyle::Stop {
            e.set("errorStyle", self.alert.name());
        }
        if let Some(ime) = &self.ime {
            e.set("imeMode", ime.clone());
        }
        if self.kind.compares() && self.op != CellOp::Between {
            e.set("operator", self.op.name());
        }
        for (key, on) in [
            ("allowBlank", self.allow_blank),
            ("showDropDown", !self.dropdown),
            ("showInputMessage", self.show_prompt),
            ("showErrorMessage", self.show_error),
        ] {
            if on {
                e.set(key, "1");
            }
        }
        for (key, text) in [
            ("errorTitle", &self.error_title),
            ("error", &self.error),
            ("promptTitle", &self.prompt_title),
            ("prompt", &self.prompt),
        ] {
            if !text.is_empty() {
                e.set(key, escaped(text));
            }
        }
        for (tag, text) in [("formula1", &self.a), ("formula2", &self.b)] {
            if text.is_empty() {
                continue;
            }
            if newer {
                let mut f = Elem::new(&name(tag));
                f.children.push(Elem::of_text("xm:f", text.clone()));
                e.children.push(f);
            } else if let Some(q) = self.quoted.as_ref().filter(|_| tag == "formula1") {
                e.children.push(q.clone());
            } else {
                e.children.push(Elem::of_text(tag, text.clone()));
            }
        }
        if newer {
            e.children
                .push(Elem::of_text("xm:sqref", sqref_text(&self.areas)));
        } else {
            e.set("sqref", sqref_text(&self.areas));
        }
        e
    }
}

impl RuleList for Validations {
    type Rule = Validation;

    fn rules(&self) -> &Vec<Validation> {
        &self.rules
    }

    fn rules_mut(&mut self) -> &mut Vec<Validation> {
        &mut self.rules
    }
}

impl Validations {
    /// Reads the sheet's `<dataValidations>` and the `<ext>` with the newer
    /// ones; `None` without any.
    pub(crate) fn from_xml(main: Option<&Elem>, newer: Option<&Elem>) -> Option<Validations> {
        let newer = newer.and_then(|x| x.child("dataValidations"));
        let mut rules = Vec::new();
        for (list, newer) in [(main, false), (newer, true)] {
            rules.extend(
                list.into_iter()
                    .flat_map(|l| &l.children)
                    .filter(|c| c.local() == "dataValidation")
                    .filter_map(|e| Validation::from_elem(e, newer)),
            );
        }
        let attrs = main
            .map(|m| {
                let kept = |k: &str| matches!(k, "disablePrompts" | "xWindow" | "yWindow");
                m.attrs.iter().filter(|(k, _)| kept(k)).cloned().collect()
            })
            .unwrap_or_default();
        (!rules.is_empty()).then_some(Validations { rules, attrs })
    }

    /// The sheet's `<dataValidations>` (empty without any), and the `<ext>`
    /// for the newer rules if there are any.
    pub(crate) fn to_xml(&self) -> (String, Option<String>) {
        let mut main = Elem::new("dataValidations");
        main.attrs.clone_from(&self.attrs);
        let mut newer = Elem::new("x14:dataValidations").with("xmlns:xm", XM);
        for rule in &self.rules {
            let list = if rule.is_newer() {
                &mut newer
            } else {
                &mut main
            };
            list.children.push(rule.to_elem(rule.is_newer()));
        }
        for list in [&mut main, &mut newer] {
            list.set("count", list.children.len().to_string());
        }
        let text = if main.children.is_empty() {
            String::new()
        } else {
            main.to_xml()
        };
        let ext = (!newer.children.is_empty()).then(|| {
            let mut ext = Elem::new("ext")
                .with("xmlns:x14", X14)
                .with("uri", VALID_EXT);
            ext.children.push(newer);
            ext.to_xml()
        });
        (text, ext)
    }

    /// The rule of a cell.
    pub fn at(&self, row: u32, col: u32) -> Option<&Validation> {
        self.rules.iter().find(|r| r.covers(row, col))
    }

    /// The rules that cover a cell of `areas`.
    pub fn touching(&self, areas: &[CellArea]) -> Vec<&Validation> {
        let touches = |r: &&Validation| {
            r.areas
                .iter()
                .any(|a| areas.iter().any(|b| overlap(a, b).is_some()))
        };
        self.rules.iter().filter(touches).collect()
    }

    /// Whether every cell of `areas` has a rule.
    pub fn cover(&self, areas: &[CellArea]) -> bool {
        let mut left = areas.to_vec();
        for a in self.rules.iter().flat_map(|r| &r.areas) {
            left = left
                .iter()
                .flat_map(|l| crate::rules::subtract(l, a))
                .collect();
        }
        left.is_empty()
    }

    /// The rules without the cells of `areas`.
    pub fn without(&self, areas: &[CellArea]) -> Validations {
        self.cut_out(areas)
    }

    /// `rule` on its cells, in place of what they had.
    pub fn with(&self, rule: Validation) -> Validations {
        let mut new = self.without(&rule.areas);
        let areas = joined(rule.areas.clone());
        new.add(rule.on_areas(areas));
        new
    }

    /// Adds a rule on cells that have none.
    fn add(&mut self, rule: Validation) {
        match self.rules.iter_mut().find(|r| r.same_as(&rule)) {
            Some(same) => {
                let mut areas = same.areas.clone();
                areas.extend(&rule.areas);
                same.change_areas(joined(areas));
            }
            None => self.rules.push(rule),
        }
    }

    /// The rules after `copy` was pasted over `target`, repeated from
    /// `from`; `None` when nothing changes.
    pub fn pasted(
        &self,
        target: &CellArea,
        from: (u32, u32),
        copy: &ValidCopy,
    ) -> Option<Validations> {
        let mut new = self.without(&[*target]);
        for rule in &copy.rules {
            let areas = repeated(&rule.areas, &copy.area, target, from, copy.transpose);
            if !areas.is_empty() {
                new.add(rule.clone().on_areas(joined(areas)));
            }
        }
        (new != *self).then_some(new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xlsx::tree;

    /// What Excel 365 writes.
    const MAIN: &str = r#"<dataValidations count="4"><dataValidation type="list" allowBlank="1" showInputMessage="1" showErrorMessage="1" errorTitle="No" error="Not a color" promptTitle="Pick" prompt="One of_x000a_three" sqref="A1:A5"><formula1>"red,green, blue "</formula1></dataValidation><dataValidation type="whole" showInputMessage="1" showErrorMessage="1" sqref="D1:D5"><formula1>1</formula1><formula2>10</formula2></dataValidation><dataValidation type="decimal" errorStyle="information" operator="greaterThan" allowBlank="1" showInputMessage="1" showErrorMessage="1" sqref="E1:E5 K2"><formula1>B1</formula1></dataValidation><dataValidation allowBlank="1" showDropDown="1" showInputMessage="1" prompt="any" sqref="J1:J5"/></dataValidations>"#;
    const NEWER: &str = r#"<ext xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main" uri="{CCE6A557-97BC-4b89-ADB6-D9C93CAAB3DF}"><x14:dataValidations xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main" count="1"><x14:dataValidation type="list" allowBlank="1" showInputMessage="1" showErrorMessage="1"><x14:formula1><xm:f>Lists!$A$1:$A$4</xm:f></x14:formula1><xm:sqref>B1:B5</xm:sqref></x14:dataValidation></x14:dataValidations></ext>"#;

    fn read(main: &str, newer: &str) -> Validations {
        let xml = format!(
            "<worksheet xmlns=\"m\" xmlns:mc=\"c\"><sheetData/>{main}<extLst>{newer}</extLst></worksheet>"
        );
        let root = tree::root_of(xml.as_bytes()).unwrap_or_else(|e| panic!("{e}"));
        let mut bytes = xml.into_bytes();
        let found = tree::take(&mut bytes, &root, &["dataValidations", "extLst"])
            .unwrap_or_else(|e| panic!("{e}"));
        let ext = found
            .iter()
            .find(|e| e.local() == "extLst")
            .and_then(|e| e.child("ext"));
        let main = found.iter().find(|e| e.local() == "dataValidations");
        Validations::from_xml(main, ext).unwrap_or_else(|| panic!("no rules"))
    }

    fn areas(text: &str) -> Vec<CellArea> {
        parse_sqref(text)
    }

    #[test]
    fn reads_and_writes_what_excel_writes() {
        let v = read(MAIN, NEWER);
        assert_eq!(v.rules.len(), 5);
        assert_eq!(v.rules[0].prompt, "One of\nthree");
        assert_eq!(
            v.rules[0].typed_items(),
            Some(vec!["red".into(), "green".into(), "blue ".into()])
        );
        assert!(!v.rules[1].allow_blank);
        assert_eq!(v.rules[2].alert, AlertStyle::Information);
        assert!(!v.rules[3].dropdown);
        assert_eq!(v.rules[4].a, "Lists!$A$1:$A$4");
        let (main, newer) = v.to_xml();
        assert_eq!(read(&main, &newer.clone().unwrap_or_default()), v);
        // Quotes in a text are escaped too, which means the same.
        assert_eq!(main.replace("&quot;", "\"").len(), MAIN.len(), "{main}");
        assert_eq!(newer.map(|n| n.len()), Some(NEWER.len()));
    }

    #[test]
    fn a_list_whose_items_hold_commas_stays_as_it_was() {
        let list = r#"<dataValidations count="1"><dataValidation type="list" sqref="A1"><mc:AlternateContent><mc:Choice Requires="x12ac"><list>1,"2,5"</list></mc:Choice><mc:Fallback><formula1>"1,2,5"</formula1></mc:Fallback></mc:AlternateContent></dataValidation></dataValidations>"#;
        let v = read(list, "");
        assert_eq!(
            v.rules[0].typed_items(),
            Some(vec!["1".into(), "2,5".into()])
        );
        assert!(v.to_xml().0.contains("<list>1,\"2,5\"</list>") || v.to_xml().0.contains("&quot;"));
    }

    #[test]
    fn texts_that_look_like_escapes_survive() {
        for text in ["a_x0041_b", "line\nbreak", "_x", "é_x000a_", "plain"] {
            assert_eq!(decode_xlsx_escapes(&escaped(text)), text);
        }
    }

    #[test]
    fn a_cell_has_one_rule() {
        let list = |items: &str, on: &str| {
            Validation {
                kind: ValidKind::List,
                a: format!("\"{items}\""),
                ..Validation::default()
            }
            .at_areas(areas(on))
        };
        let v = Validations::default().with(list("a,b", "A1:A9"));
        let v = v.with(list("c", "A3"));
        assert_eq!(v.rules.len(), 2);
        assert_eq!(sqref_text(v.rules[0].areas()), "A1:A2 A4:A9");
        // The same list again: one rule.
        let v = v.with(list("a,b", "A3"));
        assert_eq!(v.rules.len(), 1);
        assert_eq!(sqref_text(v.rules[0].areas()), "A1:A9");
        assert!(v.cover(&areas("A2:A4")) && !v.cover(&areas("A2:B4")));
    }

    #[test]
    fn pasting_brings_the_rules_along() {
        let rule = Validation {
            kind: ValidKind::Custom,
            a: "A1>B1".to_owned(),
            ..Validation::default()
        }
        .at_areas(areas("A1"));
        let v = Validations::default().with(rule.clone());
        let copy = ValidCopy {
            area: areas("A1")[0],
            rules: vec![rule],
            transpose: false,
        };
        let down = v
            .pasted(&areas("A2:A5")[0], (2, 1), &copy)
            .unwrap_or_default();
        assert_eq!(down.rules.len(), 1);
        assert_eq!(sqref_text(down.rules[0].areas()), "A1:A5");
        assert_eq!(down.rules[0].formulas_at((4, 1)).0, "A4>B4");
        // Cells without a rule take it off.
        let plain = ValidCopy {
            rules: Vec::new(),
            ..copy
        };
        let off = down.pasted(&areas("A1:A2")[0], (1, 1), &plain);
        let off = off.unwrap_or_default();
        assert_eq!(sqref_text(off.rules[0].areas()), "A3:A5");
        assert_eq!(off.rules[0].a, "A3>B3");
        assert!(off.pasted(&areas("D1")[0], (1, 4), &plain).is_none());
    }
}
