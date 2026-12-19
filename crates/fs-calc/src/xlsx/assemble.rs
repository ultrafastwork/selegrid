//! Puts the blocks of a sheet's rows into IronCalc's sheet, in file order:
//! numbers the formulas as IronCalc's importer does (each distinct R1C1
//! formula once, shared formulas through their `si`), adds texts to the
//! shared strings, and turns the values an array formula covers into its
//! spill cells.

use std::collections::HashMap;

use ironcalc::base::types::{Cell, Row, SheetData, SpillValue};

use super::cells::{Block, Draft, Event};

/// The workbook's shared strings while the sheets are read; the index from
/// text to position is built the first time a cell needs it (most files
/// have no cells that do).
pub(crate) struct StringTable {
    strings: Vec<String>,
    index: Option<HashMap<String, i32>>,
}

impl StringTable {
    pub(crate) fn new(strings: Vec<String>) -> Self {
        Self {
            strings,
            index: None,
        }
    }

    /// The position of `s`, appending it if it is new (the first
    /// occurrence counts, as IronCalc's table does).
    pub(crate) fn index_of(&mut self, s: &str) -> i32 {
        let strings = &self.strings;
        let index = self.index.get_or_insert_with(|| {
            let mut index = HashMap::with_capacity(strings.len());
            for (i, s) in strings.iter().enumerate() {
                index
                    .entry(s.clone())
                    .or_insert(i32::try_from(i).unwrap_or(i32::MAX));
            }
            index
        });
        if let Some(i) = index.get(s) {
            return *i;
        }
        let i = i32::try_from(self.strings.len()).unwrap_or(i32::MAX);
        self.strings.push(s.to_owned());
        index.insert(s.to_owned(), i);
        i
    }

    pub(crate) fn into_strings(self) -> Vec<String> {
        self.strings
    }
}

/// A shared formula as the file wrote it, to write it back the same way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedGroup {
    /// The cell holding the formula's text.
    pub anchor: (i32, i32),
    /// The cells the file says share it: (row1, column1, row2, column2).
    pub range: (i32, i32, i32, i32),
    /// The text as written in the file.
    pub text: String,
    /// The formula in IronCalc's R1C1 form (the cells sharing it hold it).
    pub rc: String,
}

/// Formula texts of one sheet as the file wrote them, where IronCalc would
/// write them differently.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SheetFormulas {
    /// (row, column) → text, for formulas of their own and array formulas.
    pub texts: HashMap<(i32, i32), String>,
    pub groups: Vec<SharedGroup>,
}

/// One sheet being built.
#[derive(Default)]
pub(crate) struct SheetBuild {
    pub sheet_data: SheetData,
    pub rows: Vec<Row>,
    pub shared_formulas: Vec<String>,
    pub formulas: SheetFormulas,
    formula_lookup: HashMap<String, i32>,
    index_map: HashMap<i32, i32>,
    array_cell: HashMap<(i32, i32), (i32, i32)>,
    grouped: HashMap<i32, usize>,
}

impl SheetBuild {
    fn find_or_add(&mut self, rc: &str) -> i32 {
        if let Some(i) = self.formula_lookup.get(rc) {
            return *i;
        }
        let i = i32::try_from(self.shared_formulas.len()).unwrap_or(i32::MAX);
        self.formula_lookup.insert(rc.to_owned(), i);
        self.shared_formulas.push(rc.to_owned());
        i
    }

    /// Adds the next block of rows.
    pub(crate) fn add(&mut self, block: Block, strings: &mut StringTable) {
        let Block {
            rows,
            row_styles,
            cells,
            formulas,
            texts,
            originals,
        } = block;
        self.rows.extend(row_styles);
        for (row, column, text) in originals {
            self.formulas.texts.insert((row, column), text);
        }
        // A formula's index, once looked up in this block.
        let mut known: Vec<Option<i32>> = vec![None; formulas.len()];
        let mut cells = cells.into_iter();
        let mut out: Vec<(i32, Cell)> = Vec::new();
        for row in rows {
            out.clear();
            for _ in row.start..row.end {
                let Some((r, c, draft)) = cells.next() else {
                    break;
                };
                let cell = match draft {
                    Draft::Fixed(cell) => cell,
                    Draft::Spillable(cell) => match self.array_cell.get(&(r, c)) {
                        Some(&a) => spill(cell, a),
                        None => cell,
                    },
                    Draft::Text {
                        text,
                        style,
                        spillable,
                    } => {
                        let text = texts.get(text as usize).map_or("", String::as_str);
                        let si = strings.index_of(text);
                        match self.array_cell.get(&(r, c)) {
                            Some(&a) if spillable => Cell::SpillCell {
                                v: SpillValue::Text(text.to_owned()),
                                s: style,
                                a,
                            },
                            _ => Cell::SharedString { si, s: style },
                        }
                    }
                    Draft::Formula { event, mut cell } => {
                        let f = self.formula_index(event, r, c, &formulas, &texts, &mut known);
                        set_formula(&mut cell, f);
                        cell
                    }
                };
                out.push((c, cell));
            }
            self.sheet_data.set_row(row.index, out.drain(..));
        }
    }

    /// IronCalc's numbering of a formula cell's formula.
    fn formula_index(
        &mut self,
        event: Event,
        r: i32,
        c: i32,
        formulas: &[String],
        texts: &[String],
        known: &mut [Option<i32>],
    ) -> i32 {
        let rc_of = |id: u32| formulas.get(id as usize).map_or("", String::as_str);
        match event {
            Event::Normal { rc } => self.lookup(rc, rc_of(rc), known),
            Event::Array { rc, range } => {
                let (row1, column1, row2, column2) = range;
                for row in row1..=row2 {
                    for column in column1..=column2 {
                        if (row, column) != (row1, column1) {
                            self.array_cell.insert((row, column), (r, c));
                        }
                    }
                }
                self.lookup(rc, rc_of(rc), known)
            }
            Event::SharedAnchor {
                si,
                rc,
                text,
                range,
            } => {
                let formula = rc_of(rc);
                let index = match self.index_map.get(&si) {
                    Some(&index) => {
                        // A cell using it came first and holds a placeholder.
                        self.formula_lookup
                            .entry(formula.to_owned())
                            .or_insert(index);
                        if let Some(slot) = usize::try_from(index)
                            .ok()
                            .and_then(|i| self.shared_formulas.get_mut(i))
                        {
                            formula.clone_into(slot);
                        }
                        index
                    }
                    None => {
                        let index = self.lookup(rc, formula, known);
                        self.index_map.insert(si, index);
                        index
                    }
                };
                if let Some(range) = range
                    && !self.grouped.contains_key(&si)
                {
                    self.grouped.insert(si, self.formulas.groups.len());
                    self.formulas.groups.push(SharedGroup {
                        anchor: (r, c),
                        range,
                        text: texts.get(text as usize).cloned().unwrap_or_default(),
                        rc: formula.to_owned(),
                    });
                }
                index
            }
            Event::SharedChild { si } => match self.index_map.get(&si) {
                Some(&index) => index,
                None => {
                    self.shared_formulas.push(String::new());
                    let index = i32::try_from(self.shared_formulas.len() - 1).unwrap_or(i32::MAX);
                    self.index_map.insert(si, index);
                    index
                }
            },
        }
    }

    fn lookup(&mut self, id: u32, rc: &str, known: &mut [Option<i32>]) -> i32 {
        if let Some(Some(i)) = known.get(id as usize) {
            return *i;
        }
        let i = self.find_or_add(rc);
        if let Some(slot) = known.get_mut(id as usize) {
            *slot = Some(i);
        }
        i
    }
}

fn spill(cell: Cell, a: (i32, i32)) -> Cell {
    match cell {
        Cell::NumberCell { v, s } => Cell::SpillCell {
            v: SpillValue::Number(v),
            s,
            a,
        },
        Cell::BooleanCell { v, s } => Cell::SpillCell {
            v: SpillValue::Boolean(v),
            s,
            a,
        },
        Cell::ErrorCell { ei, s } => Cell::SpillCell {
            v: SpillValue::Error(ei),
            s,
            a,
        },
        other => other,
    }
}

fn set_formula(cell: &mut Cell, index: i32) {
    match cell {
        Cell::CellFormula { f, .. } | Cell::ArrayFormula { f, .. } => *f = index,
        _ => {}
    }
}
