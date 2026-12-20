//! What the file keeps outside the engine ([`crate::keep`]) follows the
//! rows, columns and sheets the user inserted, deleted or renamed (M6).
//!
//! The engine logs each change ([`SheetChange`]); saving applies the whole
//! log, in order, to the elements and parts kept from the original file:
//! protected ranges, ignored errors, AutoFilter and page
//! breaks of a sheet, its pictures' anchors, notes, threaded comments and
//! tables, and the ranges of every chart. An element whose cells are all
//! deleted goes, as in Excel.

use fs_calc::structure::{
    Axis, LineShift, SheetChange, SortedRows, remove_sheet_in_formula, rename_in_formula,
    shift_formula_text, shift_reference, shift_sqref,
};
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::xml;

/// What to do with a start tag.
pub(crate) enum TagAct {
    Keep,
    /// The element and all inside it go.
    Drop,
    /// New values for some attributes (qualified names as written).
    Set(Vec<(String, String)>),
}

/// What to do with a text.
pub(crate) enum TextAct {
    Keep,
    Set(String),
    /// The element `n` levels above the text's element goes (0: the text's
    /// own element).
    DropUp(usize),
}

/// Containers whose `count` is the number of their children.
const COUNTED: [&str; 5] = [
    "dataValidations",
    "rowBreaks",
    "colBreaks",
    "tableColumns",
    "tableParts",
];
/// Containers that go when nothing is left in them.
const DROP_WHEN_EMPTY: [&str; 10] = [
    "dataValidations",
    "rowBreaks",
    "colBreaks",
    "protectedRanges",
    "ignoredErrors",
    "sparklines",
    "sparklineGroup",
    "sparklineGroups",
    "ext",
    "tableParts",
];

/// Sees a start tag: its ancestors' and its own local names, its attributes.
pub(crate) type OnTag<'a> = dyn FnMut(&[String], &[(String, String)]) -> TagAct + 'a;

struct Frame {
    local: String,
    out_start: usize,
    tag_end: usize,
    drop: bool,
    children: usize,
}

/// `text` (an XML fragment) rewritten: `on_tag` sees each start tag (its
/// ancestors' and its own local names, its attributes), `on_text` each
/// text (the names, unescaped). `None` when the whole fragment goes.
pub(crate) fn rewrite(
    text: &str,
    on_tag: &mut OnTag<'_>,
    on_text: &mut dyn FnMut(&[String], &str) -> TextAct,
) -> Result<Option<String>, String> {
    let mut reader = Reader::from_str(text);
    let mut out = String::with_capacity(text.len() + 64);
    let mut stack: Vec<Frame> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut skipping = 0usize;
    let mut any_root = false;
    // Where a text being gathered starts.
    let mut pending: Option<usize> = None;
    loop {
        let before = usize::try_from(reader.buffer_position()).unwrap_or(0);
        let event = reader.read_event().map_err(|e| format!("bad XML: {e}"))?;
        let after = usize::try_from(reader.buffer_position()).unwrap_or(0);
        let raw = text.get(before..after).ok_or("bad XML positions")?;
        match event {
            Event::Start(tag) | Event::Empty(tag) => {
                let empty = raw.ends_with("/>");
                if skipping > 0 {
                    if !empty {
                        skipping += 1;
                    }
                    continue;
                }
                let local = xml::local(tag.name().0).to_owned();
                let attrs = xml::attrs(&tag);
                names.push(local.clone());
                let tag_text = match on_tag(&names, &attrs) {
                    TagAct::Drop => {
                        names.pop();
                        if !empty {
                            skipping = 1;
                        }
                        continue;
                    }
                    TagAct::Keep => raw.to_owned(),
                    TagAct::Set(values) => set_attrs(raw, &attrs, &values)?,
                };
                if stack.is_empty() {
                    any_root = true;
                }
                let start = out.len();
                out.push_str(&tag_text);
                if empty {
                    names.pop();
                    if let Some(parent) = stack.last_mut() {
                        parent.children += 1;
                    }
                } else {
                    stack.push(Frame {
                        local,
                        out_start: start,
                        tag_end: out.len(),
                        drop: false,
                        children: 0,
                    });
                }
            }
            Event::End(_) => {
                if skipping > 0 {
                    skipping -= 1;
                    continue;
                }
                names.pop();
                let Some(frame) = stack.pop() else {
                    return Err("bad XML: an end without a start".to_owned());
                };
                out.push_str(raw);
                let emptied =
                    frame.children == 0 && DROP_WHEN_EMPTY.contains(&frame.local.as_str());
                if frame.drop || emptied {
                    out.truncate(frame.out_start);
                    continue;
                }
                if COUNTED.contains(&frame.local.as_str()) {
                    let tag = out[frame.out_start..frame.tag_end].to_owned();
                    let mut fixed = tag.clone();
                    for key in ["count", "manualBreakCount"] {
                        fixed = set_number(&fixed, key, frame.children);
                    }
                    if fixed != tag {
                        out.replace_range(frame.out_start..frame.tag_end, &fixed);
                    }
                }
                if let Some(parent) = stack.last_mut() {
                    parent.children += 1;
                }
            }
            Event::Text(_) | Event::GeneralRef(_) => {
                if skipping > 0 {
                    continue;
                }
                // Entities split a text into several events: gather them.
                let start = *pending.get_or_insert(before);
                let next = text.get(after..).unwrap_or("");
                let more = !next.is_empty() && !next.starts_with('<');
                if more {
                    continue;
                }
                pending = None;
                let raw = text.get(start..after).ok_or("bad XML positions")?;
                let plain = quick_xml::escape::unescape(raw)
                    .map(|v| v.into_owned())
                    .unwrap_or_else(|_| raw.to_owned());
                match on_text(&names, &plain) {
                    TextAct::Keep => out.push_str(raw),
                    TextAct::Set(new) => out.push_str(&escape_text(&new)),
                    TextAct::DropUp(n) => {
                        out.push_str(raw);
                        let len = stack.len();
                        if let Some(frame) = len.checked_sub(n + 1).and_then(|i| stack.get_mut(i)) {
                            frame.drop = true;
                        }
                    }
                }
            }
            Event::Eof => break,
            _ => {
                if skipping == 0 {
                    out.push_str(raw);
                }
            }
        }
    }
    Ok((any_root && !out.trim().is_empty()).then_some(out))
}

/// Text as element content: only `&`, `<` and `>` are escaped.
fn escape_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// `tag` with attribute `key`'s number set to `n` (when it has one).
fn set_number(tag: &str, key: &str, n: usize) -> String {
    for quote in ['"', '\''] {
        let open = format!(" {key}={quote}");
        if let Some(at) = tag.find(&open) {
            let start = at + open.len();
            if let Some(len) = tag[start..].find(quote) {
                return format!("{}{n}{}", &tag[..start], &tag[start + len..]);
            }
        }
    }
    tag.to_owned()
}

/// The start tag `raw` with new attribute values.
fn set_attrs(
    raw: &str,
    attrs: &[(String, String)],
    values: &[(String, String)],
) -> Result<String, String> {
    let mut tag = raw.to_owned();
    for (key, value) in values {
        let Some(old) = attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v) else {
            continue;
        };
        let new = xml::escape(value);
        let mut done = false;
        for quote in ['"', '\''] {
            let open = format!("{key}={quote}");
            let Some(at) = find_attr(&tag, &open) else {
                continue;
            };
            let start = at + open.len();
            let Some(len) = tag[start..].find(quote) else {
                continue;
            };
            tag = format!("{}{new}{}", &tag[..start], &tag[start + len..]);
            done = true;
            break;
        }
        if !done {
            return Err(format!("could not set {key} (was {old}) in {raw}"));
        }
    }
    Ok(tag)
}

/// Where attribute `open` (`name="`) starts in a tag: after whitespace, so
/// `ref="` doesn't match inside `xref="`.
fn find_attr(tag: &str, open: &str) -> Option<usize> {
    tag.match_indices(open)
        .map(|(at, _)| at)
        .find(|&at| at > 0 && tag.as_bytes()[at - 1].is_ascii_whitespace())
}

// ----- One change ---------------------------------------------------------

/// A formula's text after `change`, in a sheet that is (`own`) or isn't
/// the one whose lines changed.
pub(crate) fn formula(text: &str, change: &SheetChange, own: bool) -> String {
    match change {
        SheetChange::Lines { name, shift, .. } => {
            shift_formula_text(text, if own { name } else { "" }, name, shift)
        }
        SheetChange::Renamed { old, new, .. } => rename_in_formula(text, old, new),
        SheetChange::Removed { name, .. } => remove_sheet_in_formula(text, name),
        // A sort: what points at the cells stays.
        SheetChange::Moved { .. } | SheetChange::Sorted { .. } => text.to_owned(),
    }
}

fn lines_of(change: &SheetChange) -> Option<&LineShift> {
    match change {
        SheetChange::Lines { shift, .. } => Some(shift),
        _ => None,
    }
}

/// Elements whose text is a formula.
fn is_formula(local: &str) -> bool {
    matches!(
        local,
        "formula" | "formula1" | "formula2" | "f" | "calculatedColumnFormula" | "totalsRowFormula"
    )
}

/// One of a sheet's kept elements (its XML) after `change`; `own`: the
/// sheet is the one whose lines changed. `None`: it goes.
pub(crate) fn sheet_fragment(
    text: &str,
    change: &SheetChange,
    own: bool,
) -> Result<Option<String>, String> {
    let shift = lines_of(change).filter(|_| own);
    rewrite(
        text,
        &mut |names, attrs| {
            let Some(shift) = shift else {
                return TagAct::Keep;
            };
            let local = names.last().map_or("", String::as_str);
            if local == "brk" {
                let parent = names.iter().rev().nth(1).map_or("", String::as_str);
                let axis = if parent == "rowBreaks" {
                    Axis::Rows
                } else {
                    Axis::Cols
                };
                if axis != shift.axis {
                    return TagAct::Keep;
                }
                let Some(id) = xml::attr(attrs, "id").and_then(|v| v.parse::<u32>().ok()) else {
                    return TagAct::Keep;
                };
                return match shift.line(id.max(1)) {
                    Some(new) if new != id => TagAct::Set(vec![("id".to_owned(), new.to_string())]),
                    Some(_) => TagAct::Keep,
                    None => TagAct::Drop,
                };
            }
            let mut values = Vec::new();
            for key in ["ref", "sqref"] {
                let Some(old) = xml::attr(attrs, key) else {
                    continue;
                };
                match shift_sqref(old, shift) {
                    Some(new) => {
                        if new != old {
                            values.push((key.to_owned(), new));
                        }
                    }
                    None => return TagAct::Drop,
                }
            }
            if values.is_empty() {
                TagAct::Keep
            } else {
                TagAct::Set(values)
            }
        },
        &mut |names, value| {
            let local = names.last().map_or("", String::as_str);
            if is_formula(local) {
                let new = formula(value, change, own);
                return if new == value {
                    TextAct::Keep
                } else {
                    TextAct::Set(new)
                };
            }
            if local == "sqref"
                && let Some(shift) = shift
            {
                return match shift_sqref(value.trim(), shift) {
                    Some(new) if new == value.trim() => TextAct::Keep,
                    Some(new) => TextAct::Set(new),
                    None => TextAct::DropUp(1),
                };
            }
            TextAct::Keep
        },
    )
}

/// A drawing part of the sheet whose lines changed: its anchors move with
/// their cells (`xdr:from`, `xdr:to`, 0-based).
pub(crate) fn drawing(text: &str, shift: &LineShift) -> Result<Option<String>, String> {
    let want = match shift.axis {
        Axis::Rows => "row",
        Axis::Cols => "col",
    };
    rewrite(text, &mut |_, _| TagAct::Keep, &mut |names, value| {
        let n = names.len();
        if n < 2 || names[n - 1] != want || !matches!(names[n - 2].as_str(), "from" | "to") {
            return TextAct::Keep;
        }
        match value.trim().parse::<u32>() {
            Ok(p0) => {
                let new = anchor_line(p0, shift);
                if new == p0 {
                    TextAct::Keep
                } else {
                    TextAct::Set(new.to_string())
                }
            }
            Err(_) => TextAct::Keep,
        }
    })
}

/// Where an anchor of a drawing lies (0-based, offsets in EMU).
#[derive(Default)]
struct Place {
    /// Column, its offset, row, its offset.
    from: [u64; 4],
    to: Option<[u64; 4]>,
    /// The size a `oneCellAnchor` gives.
    size: [u64; 2],
}

/// EMU in a point and in a pixel.
const EMU_PER_PT: f64 = 12_700.0;
const EMU_PER_PX: f64 = 9_525.0;

impl Place {
    /// The row (1-based) a sort takes this with: the one it lies in, when it
    /// lies inside one and inside the sorted columns, as Excel judges it
    /// (touching the next row is being in it).
    fn row(&self, sorted: &SortedRows) -> Option<u32> {
        let line = |v: u64| u32::try_from(v).ok()?.checked_add(1);
        let (col, row) = (line(self.from[0])?, line(self.from[2])?);
        let last_col = match self.to {
            Some(to) if to[2] != self.from[2] => return None,
            Some(to) => line(to[0])?,
            None => {
                let given =
                    |sizes: &[(u32, f64)], at: u32| sizes.iter().find(|s| s.0 == at).map(|s| s.1);
                let height = given(&sorted.heights, row).unwrap_or(15.0) * EMU_PER_PT;
                if (self.from[3] + self.size[1]) as f64 >= height {
                    return None;
                }
                let mut end = (self.from[1] + self.size[0]) as f64;
                let mut last = col;
                while last <= sorted.right {
                    // Excel's pixels for a width in characters.
                    let width = given(&sorted.widths, last)
                        .map_or(64.0, |w| ((256.0 * w + 18.0) / 256.0 * 7.0).trunc());
                    if end < width * EMU_PER_PX {
                        break;
                    }
                    end -= width * EMU_PER_PX;
                    last += 1;
                }
                last
            }
        };
        (col >= sorted.left && last_col <= sorted.right).then_some(row)
    }
}

/// A drawing part of a sorted sheet: what lies inside a row goes with it,
/// whatever its "move with cells" says, as in Excel.
pub(crate) fn sorted_drawing(text: &str, sorted: &SortedRows) -> Result<Option<String>, String> {
    let is_anchor = |name: &str| matches!(name, "oneCellAnchor" | "twoCellAnchor");
    let mut places: Vec<Place> = Vec::new();
    // `on_tag` and `on_text` both add to it.
    let seen = std::cell::RefCell::new(&mut places);
    rewrite(
        text,
        &mut |names, attrs| {
            let n = names.len();
            let local = names.last().map_or("", String::as_str);
            let mut places = seen.borrow_mut();
            if is_anchor(local) {
                places.push(Place::default());
            } else if local == "ext"
                && n > 1
                && names[n - 2] == "oneCellAnchor"
                && let Some(place) = places.last_mut()
            {
                let size = |k| xml::attr(attrs, k).and_then(|v| v.parse().ok());
                place.size = [size("cx").unwrap_or(0), size("cy").unwrap_or(0)];
            }
            TagAct::Keep
        },
        &mut |names, value| {
            let n = names.len();
            if n < 3 || !is_anchor(&names[n - 3]) {
                return TextAct::Keep;
            }
            let tags = ["col", "colOff", "row", "rowOff"];
            let Some(at) = tags.iter().position(|t| *t == names[n - 1]) else {
                return TextAct::Keep;
            };
            if let Some(place) = seen.borrow_mut().last_mut() {
                // A negative offset is inside the line before: as good as 0.
                let value = value.trim().parse::<i64>().unwrap_or(0).max(0) as u64;
                match names[n - 2].as_str() {
                    "from" => place.from[at] = value,
                    "to" => place.to.get_or_insert_default()[at] = value,
                    _ => {}
                }
            }
            TextAct::Keep
        },
    )?;
    let moved: Vec<Option<u32>> = places
        .iter()
        .map(|place| {
            let row = place.row(sorted)?;
            let at = sorted.moves.binary_search_by_key(&row, |m| m.0).ok()?;
            Some(sorted.moves[at].1)
        })
        .collect();
    if moved.iter().all(Option::is_none) {
        return Ok(Some(text.to_owned()));
    }
    let next = std::cell::Cell::new(0usize);
    rewrite(
        text,
        &mut |names, _| {
            if names.last().is_some_and(|l| is_anchor(l)) {
                next.set(next.get() + 1);
            }
            TagAct::Keep
        },
        &mut |names, _| {
            let n = names.len();
            let ours = n > 2
                && names[n - 1] == "row"
                && matches!(names[n - 2].as_str(), "from" | "to")
                && is_anchor(&names[n - 3]);
            let at = next.get().checked_sub(1).filter(|_| ours);
            match at.and_then(|at| *moved.get(at)?) {
                Some(row) => TextAct::Set((row - 1).to_string()),
                None => TextAct::Keep,
            }
        },
    )
}

/// A 0-based line of an anchor after `shift`: a deleted line collapses to
/// where the deletion was.
fn anchor_line(p0: u32, shift: &LineShift) -> u32 {
    match shift.line(p0 + 1) {
        Some(p) => p - 1,
        None if shift.insert => shift.axis.max() - 1,
        None => shift.closed_at(p0 + 1) - 1,
    }
}

/// A notes part (`comments`, `threadedComments`) of the sheet whose lines
/// changed: notes move with their cells, and go with them.
pub(crate) fn notes(text: &str, shift: &LineShift) -> Result<Option<String>, String> {
    rewrite(
        text,
        &mut |names, attrs| {
            let local = names.last().map_or("", String::as_str);
            if !matches!(local, "comment" | "threadedComment") {
                return TagAct::Keep;
            }
            let Some(old) = xml::attr(attrs, "ref") else {
                return TagAct::Keep;
            };
            match shift_reference(old, shift) {
                Some(new) if new.ends_with("#REF!") => TagAct::Drop,
                Some(new) if new != old => TagAct::Set(vec![("ref".to_owned(), new)]),
                _ => TagAct::Keep,
            }
        },
        &mut |_, _| TextAct::Keep,
    )
}

/// A legacy (VML) drawing of the sheet whose lines changed: the boxes of
/// notes move with their cells. VML isn't always well-formed XML, so it is
/// read as text, a `<v:shape>` at a time.
pub(crate) fn vml(text: &str, shift: &LineShift) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("<v:shape ") {
        out.push_str(&rest[..at]);
        let shape_rest = &rest[at..];
        let Some(end) = shape_rest.find("</v:shape>") else {
            out.push_str(shape_rest);
            return out;
        };
        let end = end + "</v:shape>".len();
        let shape = &shape_rest[..end];
        if let Some(moved) = vml_shape(shape, shift) {
            out.push_str(&moved);
        }
        rest = &shape_rest[end..];
    }
    out.push_str(rest);
    out
}

/// One `<v:shape>` moved; `None` when its cell was deleted.
fn vml_shape(shape: &str, shift: &LineShift) -> Option<String> {
    let (cell_tag, anchor_places): (&str, [usize; 2]) = match shift.axis {
        Axis::Rows => ("x:Row", [2, 6]),
        Axis::Cols => ("x:Column", [0, 4]),
    };
    let mut out = shape.to_owned();
    if let Some((start, end, value)) = element_text(&out, cell_tag)
        && let Ok(p0) = value.trim().parse::<u32>()
    {
        let p = shift.line(p0 + 1)?;
        out.replace_range(start..end, &(p - 1).to_string());
    }
    if let Some((start, end, value)) = element_text(&out, "x:Anchor") {
        let mut parts: Vec<String> = value.split(',').map(|p| p.trim().to_owned()).collect();
        if parts.len() == 8 {
            for i in anchor_places {
                if let Ok(p0) = parts[i].parse::<u32>() {
                    parts[i] = anchor_line(p0, shift).to_string();
                }
            }
            out.replace_range(start..end, &parts.join(", "));
        }
    }
    Some(out)
}

/// Where a sort put each cell holding a note.
pub(crate) type Moved = std::collections::HashMap<(u32, u32), (u32, u32)>;

/// A notes part of a sorted sheet: notes go with their cells.
pub(crate) fn moved_notes(text: &str, moved: &Moved) -> Result<Option<String>, String> {
    rewrite(
        text,
        &mut |names, attrs| {
            let local = names.last().map_or("", String::as_str);
            if !matches!(local, "comment" | "threadedComment") {
                return TagAct::Keep;
            }
            let to = xml::attr(attrs, "ref")
                .and_then(cell_of)
                .and_then(|at| moved.get(&at));
            match to {
                Some(&(row, col)) => TagAct::Set(vec![(
                    "ref".to_owned(),
                    format!("{}{row}", fs_calc::column_letters(col)),
                )]),
                None => TagAct::Keep,
            }
        },
        &mut |_, _| TextAct::Keep,
    )
}

fn cell_of(a1: &str) -> Option<(u32, u32)> {
    let col = shift_column(a1)?;
    let row = a1
        .trim_start_matches(|c: char| c == '$' || c.is_ascii_alphabetic())
        .parse()
        .ok()?;
    Some((row, col))
}

/// A legacy drawing of a sorted sheet: the boxes of notes go with their
/// cells.
pub(crate) fn moved_vml(text: &str, moved: &Moved) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("<v:shape ") {
        let Some(len) = rest[at..].find("</v:shape>") else {
            break;
        };
        out.push_str(&rest[..at]);
        let shape = &rest[at..at + len];
        out.push_str(&moved_shape(shape, moved).unwrap_or_else(|| shape.to_owned()));
        rest = &rest[at + len..];
    }
    out.push_str(rest);
    out
}

fn moved_shape(shape: &str, moved: &Moved) -> Option<String> {
    let (start, end, row) = element_text(shape, "x:Row")?;
    let (_, _, col) = element_text(shape, "x:Column")?;
    let row: u32 = row.trim().parse().ok()?;
    let col: u32 = col.trim().parse().ok()?;
    let &(to, _) = moved.get(&(row + 1, col + 1))?;
    let mut out = shape.to_owned();
    out.replace_range(start..end, &(to - 1).to_string());
    if let Some((start, end, value)) = element_text(&out, "x:Anchor") {
        let mut parts: Vec<String> = value.split(',').map(|p| p.trim().to_owned()).collect();
        if parts.len() == 8 {
            let by = i64::from(to) - 1 - i64::from(row);
            for i in [2, 6] {
                if let Ok(line) = parts[i].parse::<i64>() {
                    parts[i] = (line + by).max(0).to_string();
                }
            }
            out.replace_range(start..end, &parts.join(", "));
        }
    }
    Some(out)
}

/// The span of the text inside the first `<tag>…</tag>`.
fn element_text(text: &str, tag: &str) -> Option<(usize, usize, String)> {
    let open = format!("<{tag}>");
    let start = text.find(&open)? + open.len();
    let len = text[start..].find(&format!("</{tag}>"))?;
    Some((start, start + len, text[start..start + len].to_owned()))
}

/// A table part of the sheet whose lines changed: its range moves, grows
/// or shrinks; columns inserted inside it get the headers the engine gave
/// them (`added`: place among the columns, name), deleted ones go. `None`
/// when all its cells were deleted (Excel deletes the table).
pub(crate) fn table(
    text: &str,
    shift: &LineShift,
    added: &[(u32, String)],
) -> Result<Option<String>, String> {
    let Some(old_ref) = root_attr(text, "ref") else {
        return Ok(Some(text.to_owned()));
    };
    if shift_sqref(&old_ref, shift).is_none() {
        return Ok(None);
    }
    let left = old_ref
        .split(':')
        .next()
        .and_then(shift_column)
        .unwrap_or(1);
    let mut column = 0u32;
    let deleted = |i: u32| -> bool {
        shift.axis == Axis::Cols && !shift.insert && {
            let c = left + i;
            c >= shift.at && c <= shift.last()
        }
    };
    let rewritten = rewrite(
        text,
        &mut |names, attrs| {
            let local = names.last().map_or("", String::as_str);
            if local == "tableColumn" {
                let i = column;
                column += 1;
                if deleted(i) {
                    return TagAct::Drop;
                }
                return TagAct::Keep;
            }
            if matches!(
                local,
                "table" | "autoFilter" | "sortState" | "sortCondition"
            ) && let Some(old) = xml::attr(attrs, "ref")
            {
                return match shift_sqref(old, shift) {
                    Some(new) if new != old => TagAct::Set(vec![("ref".to_owned(), new)]),
                    Some(_) => TagAct::Keep,
                    None => TagAct::Drop,
                };
            }
            TagAct::Keep
        },
        &mut |names, value| {
            let local = names.last().map_or("", String::as_str);
            if is_formula(local) {
                // A table's formulas name its columns, not cells; those
                // naming cells follow like any other.
                let new = shift_formula_text(value, "", "", shift);
                if new != value {
                    return TextAct::Set(new);
                }
            }
            TextAct::Keep
        },
    )?;
    let Some(mut out) = rewritten else {
        return Ok(None);
    };
    if !added.is_empty() {
        out = add_table_columns(&out, added)?;
    }
    Ok(Some(out))
}

/// Column number of an A1 reference's letters.
fn shift_column(a1: &str) -> Option<u32> {
    let letters: String = a1
        .trim_start_matches('$')
        .chars()
        .take_while(char::is_ascii_alphabetic)
        .collect();
    let mut n = 0u32;
    for c in letters.chars() {
        n = n * 26 + (c.to_ascii_uppercase() as u32 - 'A' as u32 + 1);
    }
    (n > 0).then_some(n)
}

/// A table part's name.
pub(crate) fn table_name(text: &str) -> Option<String> {
    root_attr(text, "name")
}

/// The value of attribute `key` on the first tag of `text`.
fn root_attr(text: &str, key: &str) -> Option<String> {
    let mut reader = Reader::from_str(text);
    loop {
        match reader.read_event() {
            Ok(Event::Start(tag) | Event::Empty(tag)) => {
                return xml::attr(&xml::attrs(&tag), key).map(str::to_owned);
            }
            Ok(Event::Eof) | Err(_) => return None,
            _ => {}
        }
    }
}

/// Puts new `<tableColumn>`s at their places (ids after the highest).
fn add_table_columns(text: &str, added: &[(u32, String)]) -> Result<String, String> {
    // Where each existing column starts, the end of the list, the ids.
    let mut reader = Reader::from_str(text);
    let mut starts = Vec::new();
    let mut list_end = None;
    let mut max_id = 0u32;
    let mut prefix = String::new();
    loop {
        let before = usize::try_from(reader.buffer_position()).unwrap_or(0);
        match reader.read_event().map_err(|e| format!("bad XML: {e}"))? {
            Event::Start(tag) | Event::Empty(tag) => {
                let name = tag.name().0.to_owned();
                if xml::local(&name) == "tableColumn" {
                    starts.push(before);
                    prefix = name.strip_suffix("tableColumn").unwrap_or("").to_owned();
                    let attrs = xml::attrs(&tag);
                    if let Some(id) = xml::attr(&attrs, "id").and_then(|v| v.parse::<u32>().ok()) {
                        max_id = max_id.max(id);
                    }
                }
            }
            Event::End(tag) => {
                if xml::local(tag.name().0) == "tableColumns" {
                    list_end = Some(before);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let list_end = list_end.ok_or("a table without its columns")?;
    let mut inserts: Vec<(usize, String)> = Vec::new();
    // The places count the columns once the new ones are in: put them in
    // order, each before the column now at its place.
    for (k, (place, name)) in added.iter().enumerate() {
        let original = (*place as usize).saturating_sub(k);
        let at = starts.get(original).copied().unwrap_or(list_end);
        max_id += 1;
        inserts.push((
            at,
            format!(
                "<{prefix}tableColumn id=\"{max_id}\" name=\"{}\"/>",
                xml::escape(name)
            ),
        ));
    }
    inserts.sort_by_key(|(at, _)| *at);
    let mut out = String::with_capacity(text.len() + 64 * inserts.len());
    let mut at = 0;
    for (pos, piece) in inserts {
        out.push_str(&text[at..pos]);
        out.push_str(&piece);
        at = pos;
    }
    out.push_str(&text[at..]);
    // The count.
    let count = starts.len() + added.len();
    let open = out
        .find("tableColumns")
        .ok_or("a table without its columns")?;
    let tag_end = out[open..].find('>').map_or(out.len(), |e| open + e);
    let tag = set_number(&out[open - 1..tag_end], "count", count);
    out.replace_range(open - 1..tag_end, &tag);
    Ok(out)
}

/// A chart's ranges (`<c:f>`) after `change` (charts name their sheets).
pub(crate) fn chart(text: &str, change: &SheetChange) -> Result<Option<String>, String> {
    rewrite(text, &mut |_, _| TagAct::Keep, &mut |names, value| {
        if names.last().is_some_and(|n| n == "f") {
            let new = formula(value, change, false);
            if new != value {
                return TextAct::Set(new);
            }
        }
        TextAct::Keep
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Excel's answers: rows 2 to 13 of A:C turned round (row r to 15 - r).
    #[test]
    fn a_sort_takes_what_lies_inside_a_row() {
        let place = |tag: &str, col: u32, row: u32, off: u32| {
            format!(
                "<x:{tag}><x:col>{col}</x:col><x:colOff>9</x:colOff><x:row>{row}</x:row>\
                 <x:rowOff>{off}</x:rowOff></x:{tag}>"
            )
        };
        let two = |from: (u32, u32), to: (u32, u32)| {
            format!(
                "<x:twoCellAnchor editAs=\"absolute\">{}{}<x:pic/></x:twoCellAnchor>",
                place("from", from.0, from.1, 5),
                place("to", to.0, to.1, 0)
            )
        };
        let one = |col: u32, row: u32, cx: u32, cy: u32| {
            format!(
                "<x:oneCellAnchor>{}<x:ext cx=\"{cx}\" cy=\"{cy}\"/><x:pic><a:ext cx=\"1\" \
                 cy=\"1\"/></x:pic></x:oneCellAnchor>",
                place("from", col, row, 5)
            )
        };
        let rows_of = |text: &str| -> Vec<String> {
            text.split("<x:row>")
                .skip(1)
                .filter_map(|s| s.split('<').next())
                .map(str::to_owned)
                .collect()
        };
        let all = [
            // Inside B4; from B4 into C4; into D4, past the sort.
            two((1, 3), (1, 3)),
            two((1, 3), (2, 3)),
            two((1, 3), (3, 3)),
            // Reaching the next row; in D, outside; in row 20, outside.
            two((1, 4), (1, 5)),
            two((3, 3), (3, 3)),
            two((1, 19), (1, 19)),
            // 40 pt rows: 30 pt tall, 40 pt tall; 100 pixels wide from B
            // (into C) and from C (into D).
            one(1, 5, 9525, 30 * 12_700),
            one(1, 5, 9525, 40 * 12_700),
            one(1, 5, 100 * 9525, 12_700),
            one(2, 5, 100 * 9525, 12_700),
        ];
        let text = format!("<x:wsDr>{}</x:wsDr>", all.concat());
        let sorted = SortedRows {
            left: 1,
            right: 3,
            moves: (2..=13).map(|r| (r, 15 - r)).collect(),
            heights: (2..=13).map(|r| (r, 40.0)).collect(),
            widths: Vec::new(),
        };
        let got = match sorted_drawing(&text, &sorted) {
            Ok(Some(got)) => got,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            rows_of(&got),
            [
                "10", "10", "10", "10", "3", "3", "4", "5", "3", "3", "19", "19", "8", "5", "8",
                "5"
            ]
        );
        assert_eq!(got.len(), text.len() + 4, "nothing else changed");
    }

    fn rows_out(at: u32, n: u32) -> SheetChange {
        SheetChange::Lines {
            sheet_id: 1,
            name: "Sheet1".to_owned(),
            shift: LineShift::delete(Axis::Rows, at, n),
            table_columns: Vec::new(),
        }
    }

    fn ok<T>(r: Result<T, String>) -> T {
        r.unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn data_validation_follows_and_goes() {
        let dv = r#"<dataValidations count="2"><dataValidation type="list" sqref="A5:A9 C3"><formula1>$F$4:$F$8</formula1></dataValidation><dataValidation type="whole" sqref="B3"><formula1>1</formula1></dataValidation></dataValidations>"#;
        let out = ok(sheet_fragment(dv, &rows_out(3, 1), true));
        assert_eq!(
            out.as_deref(),
            Some(
                r#"<dataValidations count="1"><dataValidation type="list" sqref="A4:A8"><formula1>$F$3:$F$7</formula1></dataValidation></dataValidations>"#
            )
        );
        // Another sheet: only references naming the sheet move.
        let other = r#"<dataValidations count="1"><dataValidation sqref="A5"><formula1>Sheet1!$A$5:$A$9</formula1></dataValidation></dataValidations>"#;
        let out = ok(sheet_fragment(other, &rows_out(3, 1), false));
        assert_eq!(
            out.as_deref(),
            Some(
                r#"<dataValidations count="1"><dataValidation sqref="A5"><formula1>Sheet1!$A$4:$A$8</formula1></dataValidation></dataValidations>"#
            )
        );
        // All of it deleted.
        let one = r#"<dataValidations count="1"><dataValidation sqref="C3"/></dataValidations>"#;
        assert_eq!(ok(sheet_fragment(one, &rows_out(3, 1), true)), None);
        // Renamed sheet.
        let renamed = SheetChange::Renamed {
            sheet_id: 1,
            old: "Sheet1".to_owned(),
            new: "My data".to_owned(),
        };
        let out = ok(sheet_fragment(other, &renamed, false)).unwrap_or_default();
        assert!(out.contains("'My data'!$A$5:$A$9"), "{out}");
    }

    #[test]
    fn x14_validation_and_breaks() {
        let ext = r#"<ext uri="{CCE6A557-97BC-4b89-ADB6-D9C93CAAB3DF}" xmlns:x14="x"><x14:dataValidations count="1" xmlns:xm="m"><x14:dataValidation type="list"><x14:formula1><xm:f>Lists!$A$1:$A$3</xm:f></x14:formula1><xm:sqref>D3</xm:sqref></x14:dataValidation></x14:dataValidations></ext>"#;
        assert_eq!(ok(sheet_fragment(ext, &rows_out(3, 1), true)), None);
        let out = ok(sheet_fragment(ext, &rows_out(1, 1), true));
        assert!(out.is_some_and(|o| o.contains("<xm:sqref>D2</xm:sqref>")));
        let breaks = r#"<rowBreaks count="2" manualBreakCount="2"><brk id="3" max="16383" man="1"/><brk id="10" max="16383" man="1"/></rowBreaks>"#;
        let out = ok(sheet_fragment(breaks, &rows_out(3, 1), true));
        assert_eq!(
            out.as_deref(),
            Some(
                r#"<rowBreaks count="1" manualBreakCount="1"><brk id="9" max="16383" man="1"/></rowBreaks>"#
            )
        );
    }

    #[test]
    fn anchors_notes_and_vml_move() {
        let d = r#"<xdr:wsDr xmlns:xdr="x"><xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>4</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>9</xdr:row><xdr:rowOff>5</xdr:rowOff></xdr:to></xdr:twoCellAnchor></xdr:wsDr>"#;
        let shift = LineShift::insert(Axis::Rows, 2, 3);
        let out = ok(drawing(d, &shift)).unwrap_or_default();
        assert!(out.contains("<xdr:row>7</xdr:row>"), "{out}");
        assert!(out.contains("<xdr:row>12</xdr:row>"), "{out}");
        assert!(out.contains("<xdr:col>1</xdr:col>"), "{out}");
        let c = r#"<comments><commentList><comment ref="B5" authorId="0"><text/></comment><comment ref="B3" authorId="0"><text/></comment></commentList></comments>"#;
        let out = ok(notes(c, &LineShift::delete(Axis::Rows, 3, 1))).unwrap_or_default();
        assert_eq!(
            out,
            r#"<comments><commentList><comment ref="B4" authorId="0"><text/></comment></commentList></comments>"#
        );
        let v = "<xml><v:shape id=\"a\"><x:ClientData ObjectType=\"Note\"><x:Anchor>\n 2, 15, 3, 10, 4, 15, 7, 4</x:Anchor><x:Row>4</x:Row><x:Column>1</x:Column></x:ClientData></v:shape><v:shape id=\"b\"><x:ClientData><x:Row>2</x:Row><x:Column>1</x:Column></x:ClientData></v:shape></xml>";
        let out = vml(v, &LineShift::delete(Axis::Rows, 3, 1));
        assert!(out.contains("<x:Row>3</x:Row>"), "{out}");
        assert!(!out.contains("id=\"b\""), "{out}");
        assert!(out.contains("2, 15, 2, 10, 4, 15, 6, 4"), "{out}");
    }

    #[test]
    fn notes_go_with_sorted_cells() {
        let moved = Moved::from([((5, 2), (3, 2)), ((3, 2), (5, 2))]);
        let c = r#"<comments><commentList><comment ref="B5" authorId="0"><text/></comment><comment ref="B9" authorId="0"><text/></comment></commentList></comments>"#;
        let out = ok(moved_notes(c, &moved)).unwrap_or_default();
        assert!(
            out.contains(r#"ref="B3""#) && out.contains(r#"ref="B9""#),
            "{out}"
        );
        let v = "<xml><v:shape id=\"a\"><x:Anchor>2, 15, 3, 10, 4, 15, 7, 4</x:Anchor><x:Row>4</x:Row><x:Column>1</x:Column></v:shape><v:shape id=\"b\"><x:Row>8</x:Row><x:Column>1</x:Column></v:shape></xml>";
        let out = moved_vml(v, &moved);
        assert!(out.contains("<x:Row>2</x:Row>"), "{out}");
        assert!(out.contains("2, 15, 1, 10, 4, 15, 5, 4"), "{out}");
        assert!(
            out.contains("<x:Row>8</x:Row>") && out.ends_with("</v:shape></xml>"),
            "{out}"
        );
    }

    #[test]
    fn tables_grow_shrink_and_go() {
        let t = r#"<table id="1" name="T" displayName="T" ref="B2:D6"><autoFilter ref="B2:D6"/><tableColumns count="3"><tableColumn id="1" name="A"/><tableColumn id="2" name="B"/><tableColumn id="3" name="C"/></tableColumns></table>"#;
        let ins = LineShift::insert(Axis::Cols, 3, 1);
        let out = ok(table(t, &ins, &[(1, "Column1".to_owned())])).unwrap_or_default();
        assert!(out.contains(r#"ref="B2:E6""#), "{out}");
        assert!(
            out.contains(r#"<tableColumns count="4"><tableColumn id="1" name="A"/><tableColumn id="4" name="Column1"/><tableColumn id="2""#),
            "{out}"
        );
        let del = LineShift::delete(Axis::Cols, 3, 1);
        let out = ok(table(t, &del, &[])).unwrap_or_default();
        assert!(out.contains(r#"ref="B2:C6""#), "{out}");
        assert!(out.contains(r#"<tableColumns count="2"><tableColumn id="1" name="A"/><tableColumn id="3" name="C"/>"#), "{out}");
        assert_eq!(
            ok(table(t, &LineShift::delete(Axis::Rows, 1, 10), &[])),
            None
        );
    }

    #[test]
    fn charts_follow_sheets() {
        let c = r#"<c:chartSpace xmlns:c="c"><c:ser><c:val><c:numRef><c:f>Sheet1!$B$2:$B$9</c:f></c:numRef></c:val></c:ser></c:chartSpace>"#;
        let out = ok(chart(c, &rows_out(3, 2))).unwrap_or_default();
        assert!(out.contains("<c:f>Sheet1!$B$2:$B$7</c:f>"), "{out}");
        let gone = SheetChange::Removed {
            sheet_id: 1,
            name: "Sheet1".to_owned(),
        };
        let out = ok(chart(c, &gone)).unwrap_or_default();
        assert!(out.contains("<c:f>#REF!</c:f>"), "{out}");
    }
}
