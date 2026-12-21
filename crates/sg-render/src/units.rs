//! Excel's size units and screen points.
//!
//! Screen sizes are points (DIPs, 1/96 inch): one point is one pixel at
//! 100% scaling, as in Excel's own pixel sizes. Excel stores column widths
//! in characters of the workbook's default font's widest digit (`digit`
//! pixels: 7 for Calibri 11) plus padding, and row heights in typographic
//! points (1/72 inch).

/// Width in pixels of the widest digit of Calibri 11 at 96 DPI.
pub const MAX_DIGIT_WIDTH: f64 = 7.0;

/// Excel's default column width as stored in files (8.43 characters shown,
/// 64 pixels).
pub const DEFAULT_COLUMN_WIDTH_CHARS: f64 = 9.140625;

/// Excel's default row height in typographic points (20 pixels).
pub const DEFAULT_ROW_HEIGHT_PT: f64 = 15.0;

/// The largest row height Excel allows, in typographic points.
pub const MAX_ROW_HEIGHT_PT: f64 = 409.0;

/// The largest column width Excel allows, in characters.
pub const MAX_COLUMN_WIDTH_CHARS: f64 = 255.0;

/// Screen width of a column whose file width is `chars` (Excel's
/// `Truncate(((256 * w + Truncate(128 / mdw)) / 256) * mdw)`).
pub fn column_chars_to_points(chars: f64, digit: f64) -> f64 {
    if !chars.is_finite() || chars <= 0.0 {
        return 0.0;
    }
    (((256.0 * chars + (128.0 / digit).trunc()) / 256.0) * digit).trunc()
}

/// File width of a column `points` wide (Excel's
/// `Truncate(pixels / mdw * 256) / 256`), whole pixels only.
pub fn column_points_to_chars(points: f64, digit: f64) -> f64 {
    if !points.is_finite() || points <= 0.0 {
        return 0.0;
    }
    ((points.round() / digit * 256.0).trunc() / 256.0).min(MAX_COLUMN_WIDTH_CHARS)
}

/// Screen height of a row of `pt` typographic points: whole pixels, rounded
/// down unless it is within a twentieth of a point of the next (what Excel
/// does: 12.7 pt is 17 pixels, 33.6 pt is 44).
pub fn row_pt_to_points(pt: f64) -> f64 {
    if !pt.is_finite() || pt <= 0.0 {
        return 0.0;
    }
    ((pt * 20.0 + 1.0) / 15.0 + 1e-9).floor()
}

/// Typographic points of a row `points` high (whole pixels, as Excel keeps
/// them: 20 pixels is 15 pt).
pub fn row_points_to_pt(points: f64) -> f64 {
    if !points.is_finite() || points <= 0.0 {
        return 0.0;
    }
    (points.round() * 72.0 / 96.0).min(MAX_ROW_HEIGHT_PT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excel_defaults() {
        let seven = MAX_DIGIT_WIDTH;
        assert_eq!(
            column_chars_to_points(DEFAULT_COLUMN_WIDTH_CHARS, seven),
            64.0
        );
        assert_eq!(
            column_points_to_chars(64.0, seven),
            DEFAULT_COLUMN_WIDTH_CHARS
        );
        assert_eq!(row_pt_to_points(DEFAULT_ROW_HEIGHT_PT), 20.0);
        assert_eq!(row_points_to_pt(20.0), 15.0);
    }

    #[test]
    fn round_trips_whole_pixels() {
        for px in 1..=1000 {
            let px = f64::from(px);
            for digit in [5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 20.0] {
                let chars = column_points_to_chars(px, digit);
                if chars < MAX_COLUMN_WIDTH_CHARS {
                    assert_eq!(column_chars_to_points(chars, digit), px);
                }
            }
        }
        for px in 1..=545 {
            let px = f64::from(px);
            assert_eq!(row_pt_to_points(row_points_to_pt(px)), px);
        }
    }

    /// Measured in Excel 16: heights in a file and the pixels they get.
    #[test]
    fn rows_round_as_excel_does() {
        for (pt, px) in [
            (12.6, 16.0),
            (12.7, 17.0),
            (13.4, 17.0),
            (13.5, 18.0),
            (14.4, 19.0),
            (15.6, 20.0),
            (15.7, 21.0),
            (18.6, 24.0),
            (28.8, 38.0),
            (30.4, 40.0),
            (33.6, 44.0),
            (33.74, 45.0),
            (38.65, 51.0),
            (44.45, 59.0),
            (52.35, 69.0),
        ] {
            assert_eq!(row_pt_to_points(pt), px, "{pt} pt");
        }
    }

    #[test]
    fn zero_and_garbage() {
        assert_eq!(column_chars_to_points(0.0, 7.0), 0.0);
        assert_eq!(column_chars_to_points(f64::NAN, 7.0), 0.0);
        assert_eq!(column_points_to_chars(-3.0, 7.0), 0.0);
        assert_eq!(row_pt_to_points(-1.0), 0.0);
        assert_eq!(row_points_to_pt(f64::INFINITY), 0.0);
    }

    #[test]
    fn clamps_to_excel_limits() {
        assert_eq!(
            column_points_to_chars(100_000.0, 7.0),
            MAX_COLUMN_WIDTH_CHARS
        );
        assert_eq!(row_points_to_pt(10_000.0), MAX_ROW_HEIGHT_PT);
    }
}
