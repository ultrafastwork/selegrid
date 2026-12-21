//! How each sheet is shown (`<sheetView>`): its zoom, gridlines, headings,
//! zeros and formulas, the selection and how far it is scrolled. IronCalc
//! knows only the frozen panes and gridlines, so the rest is read and written
//! here. A view is not part of the undo history (as in Excel): the app keeps
//! what the user changes and hands it over when saving ([`Views`]).

use crate::clip::column_letters;
use crate::filter::parse_area;
use crate::rules::{parse_sqref, sqref_text};
use crate::xlsx::tree::Elem;
use crate::{CellArea, MAX_COLS, MAX_ROWS};

/// The smallest and largest zoom (percent), Excel's.
pub const ZOOM_RANGE: (u32, u32) = (10, 400);

/// How a sheet is shown.
#[derive(Debug, Clone, PartialEq)]
pub struct SheetView {
    /// Percent.
    pub zoom: u32,
    pub gridlines: bool,
    pub headings: bool,
    /// Cells that hold zero show it.
    pub zeros: bool,
    /// Cells show their formulas instead of their values.
    pub formulas: bool,
    /// The active cell (row, column) and the selected areas.
    pub active: (u32, u32),
    pub selected: Vec<CellArea>,
    /// The first row and column shown past the frozen ones (`None`: the
    /// first there are).
    pub top_left: Option<(u32, u32)>,
}

impl Default for SheetView {
    fn default() -> Self {
        SheetView {
            zoom: 100,
            gridlines: true,
            headings: true,
            zeros: true,
            formulas: false,
            active: (1, 1),
            selected: vec![cell(1, 1)],
            top_left: None,
        }
    }
}

/// How the sheets are shown when saving: the sheet in front, and the views
/// of those the app has shown, by sheet id.
#[derive(Debug, Clone, Default)]
pub struct Views {
    pub active: u32,
    pub sheets: Vec<(u32, SheetView)>,
}

fn cell(row: u32, col: u32) -> CellArea {
    CellArea {
        top: row,
        left: col,
        bottom: row,
        right: col,
    }
}

fn cell_name((row, col): (u32, u32)) -> String {
    format!("{}{row}", column_letters(col))
}

fn cell_at(e: &Elem, key: &str) -> Option<(u32, u32)> {
    let a = parse_area(e.attr(key)?)?;
    (a.top <= MAX_ROWS && a.left <= MAX_COLS).then_some((a.top, a.left))
}

/// The file's `<pane>`, when it freezes rows or columns.
fn frozen_pane(e: &Elem) -> Option<&Elem> {
    e.child("pane")
        .filter(|p| matches!(p.attr("state"), Some("frozen" | "frozenSplit")))
}

/// The rows and columns the file freezes.
pub(crate) fn frozen(e: &Elem) -> (u32, u32) {
    let lines = |p: &Elem, key: &str, most: u32| {
        // Written as a decimal number, whole for frozen panes.
        let n = p.num::<f64>(key).unwrap_or(0.0);
        (n >= 1.0 && n < f64::from(most)).then_some(n as u32)
    };
    frozen_pane(e).map_or((0, 0), |p| {
        (
            lines(p, "ySplit", MAX_ROWS).unwrap_or(0),
            lines(p, "xSplit", MAX_COLS).unwrap_or(0),
        )
    })
}

/// Which attribute holds the zoom of the normal view: in the others
/// (Page Break Preview, Page Layout) `zoomScale` is their own.
fn zoom_key(e: &Elem) -> &'static str {
    match e.attr("view") {
        None | Some("normal") => "zoomScale",
        Some(_) => "zoomScaleNormal",
    }
}

impl SheetView {
    /// The view the file's `<sheetView>` describes.
    pub(crate) fn from_xml(e: &Elem) -> SheetView {
        let zoom = e.num::<u32>(zoom_key(e)).filter(|z| *z > 0).unwrap_or(100);
        let pane = e.child("pane");
        let in_pane = pane.and_then(|p| p.attr("activePane")).unwrap_or("topLeft");
        let selection = e
            .children
            .iter()
            .filter(|c| c.local() == "selection")
            .find(|s| s.attr("pane").unwrap_or("topLeft") == in_pane)
            .or_else(|| e.child("selection"));
        let mut active = selection
            .and_then(|s| cell_at(s, "activeCell"))
            .unwrap_or((1, 1));
        let mut selected = selection
            .and_then(|s| s.attr("sqref"))
            .map(parse_sqref)
            .unwrap_or_default();
        if selected.is_empty() {
            selected.push(cell(active.0, active.1));
        }
        if !selected
            .iter()
            .any(|a| crate::rules::contains(a, active.0, active.1))
        {
            active = (selected[0].top, selected[0].left);
        }
        SheetView {
            zoom: zoom.clamp(ZOOM_RANGE.0, ZOOM_RANGE.1),
            gridlines: e.flag("showGridLines").unwrap_or(true),
            headings: e.flag("showRowColHeaders").unwrap_or(true),
            zeros: e.flag("showZeros").unwrap_or(true),
            formulas: e.flag("showFormulas").unwrap_or(false),
            active,
            selected,
            top_left: match frozen_pane(e) {
                Some(p) => cell_at(p, "topLeftCell"),
                None => cell_at(e, "topLeftCell"),
            },
        }
    }

    /// Writes the view into the file's `<sheetView>` (or an empty one),
    /// whose other attributes stay. `frozen`: the rows and columns frozen
    /// now; `front`: the sheet is the one in front.
    pub(crate) fn write(&self, file: Option<&Elem>, frozen_now: (u32, u32), front: bool) -> Elem {
        let mut e = file.cloned().unwrap_or_else(|| Elem::new("sheetView"));
        let was = SheetView::from_xml(&e);
        let frozen_before = frozen(&e);
        // A pane that is split but not frozen stays as the file has it.
        let split = e.child("pane").is_some() && frozen_pane(&e).is_none();
        let split = split && frozen_now == (0, 0) && self.same_place(&was);
        if !split {
            e.children
                .retain(|c| !matches!(c.local(), "pane" | "selection" | "pivotSelection"));
        }

        if self.zoom != was.zoom {
            let key = zoom_key(&e);
            for k in [key, "zoomScaleNormal"] {
                if self.zoom == 100 {
                    e.attrs.retain(|(name, _)| name != k);
                } else {
                    e.set(k, self.zoom.to_string());
                }
            }
        }
        for (key, now, usual) in [
            ("showGridLines", self.gridlines, true),
            ("showRowColHeaders", self.headings, true),
            ("showZeros", self.zeros, true),
            ("showFormulas", self.formulas, false),
            ("tabSelected", front, false),
        ] {
            if e.flag(key).unwrap_or(usual) == now {
                continue;
            }
            e.attrs.retain(|(name, _)| name != key);
            if now != usual {
                e.set(key, if now { "1" } else { "0" });
            }
        }
        if e.attr("workbookViewId") != Some("0") {
            e.set("workbookViewId", "0");
        }
        if split {
            return e;
        }

        let (rows, cols) = frozen_now;
        let top_left = self.top_left.unwrap_or((rows + 1, cols + 1));
        // With frozen panes this one is where the frozen part starts.
        if frozen_now == (0, 0) {
            e.attrs.retain(|(name, _)| name != "topLeftCell");
            if top_left != (1, 1) {
                e.set("topLeftCell", cell_name(top_left));
            }
        } else if frozen_now != frozen_before {
            e.attrs.retain(|(name, _)| name != "topLeftCell");
        }
        let mut children = Vec::new();
        let selection = |pane: &str| {
            let mut s = Elem::new("selection");
            if !pane.is_empty() {
                s.set("pane", pane);
            }
            if self.active != (1, 1) || self.selected != [cell(1, 1)] {
                s.set("activeCell", cell_name(self.active));
                s.set("sqref", sqref_text(&self.selected));
            }
            s
        };
        if frozen_now == (0, 0) {
            children.push(selection(""));
        } else {
            let pane_name = match (rows > 0, cols > 0) {
                (true, true) => "bottomRight",
                (true, false) => "bottomLeft",
                _ => "topRight",
            };
            let mut pane = Elem::new("pane");
            if cols > 0 {
                pane.set("xSplit", cols.to_string());
            }
            if rows > 0 {
                pane.set("ySplit", rows.to_string());
            }
            let corner = (
                if rows > 0 {
                    top_left.0.max(rows + 1)
                } else {
                    1
                },
                if cols > 0 {
                    top_left.1.max(cols + 1)
                } else {
                    1
                },
            );
            // Scrolled along an axis without frozen lines: the sheet's own.
            let (along_rows, along_cols) = (rows == 0, cols == 0);
            if (along_rows && top_left.0 > 1) || (along_cols && top_left.1 > 1) {
                let first = (
                    if along_rows { top_left.0 } else { 1 },
                    if along_cols { top_left.1 } else { 1 },
                );
                e.set("topLeftCell", cell_name(first));
            }
            let corner = (
                if along_rows { top_left.0 } else { corner.0 },
                if along_cols { top_left.1 } else { corner.1 },
            );
            pane.set("topLeftCell", cell_name(corner));
            pane.set("activePane", pane_name);
            pane.set("state", "frozen");
            children.push(pane);
            if rows > 0 && cols > 0 {
                let at = |pane: &str, cell: (u32, u32)| {
                    let name = cell_name(cell);
                    Elem::new("selection")
                        .with("pane", pane)
                        .with("activeCell", name.clone())
                        .with("sqref", name)
                };
                children.push(at("topRight", (1, cols + 1)));
                children.push(at("bottomLeft", (rows + 1, 1)));
            }
            children.push(selection(pane_name));
        }
        // Extensions come last.
        children.append(&mut e.children);
        e.children = children;
        e
    }

    /// The same cells selected and scrolled to.
    fn same_place(&self, other: &SheetView) -> bool {
        self.active == other.active
            && self.selected == other.selected
            && self.top_left == other.top_left
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xlsx::tree;

    fn elem(xml: &str) -> Elem {
        let sheet = format!("<worksheet><sheetViews>{xml}</sheetViews><sheetData/></worksheet>");
        tree::find(sheet.as_bytes(), &tree::Root::default(), "sheetView")
            .unwrap_or_else(|e| panic!("{e}"))
            .unwrap_or_else(|| panic!("no view in {xml}"))
    }

    #[test]
    fn reads_what_excel_writes() {
        let v = SheetView::from_xml(&elem(
            r#"<sheetView showGridLines="0" showZeros="0" tabSelected="1" zoomScale="85" zoomScaleNormal="85" workbookViewId="0"><pane xSplit="3" ySplit="2" topLeftCell="F40" activePane="bottomRight" state="frozen"/><selection pane="topRight" activeCell="D1" sqref="D1"/><selection pane="bottomLeft" activeCell="A3" sqref="A3"/><selection pane="bottomRight" activeCell="K16" sqref="K16:L20 B3"/></sheetView>"#,
        ));
        assert_eq!(v.zoom, 85);
        assert!(!v.gridlines && v.headings && !v.zeros && !v.formulas);
        assert_eq!(v.active, (16, 11));
        assert_eq!(sqref_text(&v.selected), "K16:L20 B3");
        assert_eq!(v.top_left, Some((40, 6)));
    }

    #[test]
    fn page_break_preview_keeps_its_own_zoom() {
        let e = elem(
            r#"<sheetView view="pageBreakPreview" zoomScale="60" zoomScaleNormal="90" workbookViewId="0"/>"#,
        );
        let mut v = SheetView::from_xml(&e);
        assert_eq!(v.zoom, 90);
        v.zoom = 120;
        let out = v.write(Some(&e), (0, 0), false);
        assert_eq!(out.attr("zoomScale"), Some("60"));
        assert_eq!(out.attr("zoomScaleNormal"), Some("120"));
    }

    #[test]
    fn written_views_read_the_same() {
        let mut v = SheetView {
            zoom: 130,
            headings: false,
            formulas: true,
            active: (7, 3),
            selected: vec![cell(7, 3)],
            top_left: Some((50, 4)),
            ..SheetView::default()
        };
        for frozen_now in [(0, 0), (2, 0), (0, 3), (2, 3)] {
            let e = elem(&v.write(None, frozen_now, true).to_xml());
            assert_eq!(SheetView::from_xml(&e), v, "{}", e.to_xml());
            assert_eq!(frozen(&e), frozen_now);
            // Saved twice: nothing changes.
            assert_eq!(elem(&v.write(Some(&e), frozen_now, true).to_xml()), e);
        }
        v = SheetView::default();
        let plain = v.write(None, (0, 0), false).to_xml();
        assert_eq!(
            plain,
            r#"<sheetView workbookViewId="0"><selection/></sheetView>"#
        );
    }

    #[test]
    fn other_settings_and_a_split_stay() {
        let xml = r#"<sheetView rightToLeft="1" colorId="8" workbookViewId="0"><pane xSplit="1200" topLeftCell="F1"/><selection activeCell="B2" sqref="B2"/><selection pane="topRight"/></sheetView>"#;
        let e = elem(xml);
        let mut v = SheetView::from_xml(&e);
        assert_eq!(v.write(Some(&e), (0, 0), false).to_xml(), xml);
        // Moving about unsplits it, rather than keep a wrong place.
        v.active = (9, 9);
        v.selected = vec![cell(9, 9)];
        let moved = v.write(Some(&e), (0, 0), false);
        assert!(moved.child("pane").is_none());
        assert_eq!(moved.attr("rightToLeft"), Some("1"));
    }
}
