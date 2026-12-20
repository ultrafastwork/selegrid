//! How wide a column is: Excel counts in digits of the workbook's default
//! font, so the same number of characters is more pixels in a wider font.

use crate::style::Font;

/// The font sizes of [`DIGITS`]' columns.
const SIZES: [f64; 11] = [
    8.0, 9.0, 10.0, 11.0, 12.0, 13.0, 14.0, 16.0, 18.0, 20.0, 24.0,
];

/// Pixels of the widest digit at 96 dpi, asked of Excel 16 font by font
/// (its rounding follows no one rule). A font it doesn't have, as Aptos on a
/// PC that hasn't downloaded it, measures as Arial.
const DIGITS: [(&str, [u8; 11]); 24] = [
    ("Arial", ARIAL),
    ("Arial Narrow", [5, 5, 6, 7, 7, 8, 9, 10, 11, 12, 15]),
    ("Bahnschrift", [6, 7, 7, 9, 9, 10, 11, 12, 14, 15, 18]),
    ("Book Antiqua", [6, 6, 7, 8, 8, 9, 10, 11, 12, 14, 16]),
    ("Calibri", [6, 6, 7, 7, 8, 9, 10, 11, 12, 14, 16]),
    ("Calibri Light", [6, 6, 7, 8, 8, 9, 10, 11, 12, 14, 16]),
    ("Cambria", ARIAL),
    ("Candara", [6, 7, 7, 8, 9, 9, 10, 12, 13, 15, 18]),
    ("Century Gothic", ARIAL),
    ("Consolas", [6, 7, 7, 8, 9, 9, 10, 12, 13, 15, 18]),
    ("Constantia", [6, 7, 7, 8, 9, 9, 10, 11, 13, 15, 17]),
    ("Corbel", [6, 6, 7, 8, 8, 9, 10, 11, 13, 14, 17]),
    ("Courier New", [7, 7, 8, 9, 10, 10, 11, 13, 14, 16, 19]),
    (
        "Franklin Gothic Book",
        [6, 7, 8, 9, 9, 10, 11, 12, 14, 16, 19],
    ),
    ("Garamond", [5, 6, 6, 7, 8, 8, 9, 10, 11, 13, 15]),
    ("Georgia", [8, 8, 9, 9, 10, 10, 12, 13, 15, 17, 20]),
    (
        "Microsoft Sans Serif",
        [6, 7, 7, 8, 9, 9, 10, 12, 13, 15, 18],
    ),
    ("MS Sans Serif", [6, 6, 7, 7, 9, 9, 10, 11, 13, 14, 18]),
    ("Segoe UI", [6, 6, 7, 8, 9, 9, 10, 11, 13, 15, 17]),
    ("Tahoma", [6, 7, 7, 8, 9, 9, 10, 11, 13, 15, 17]),
    ("Times New Roman", [6, 6, 6, 7, 8, 9, 9, 11, 12, 14, 16]),
    ("Trebuchet MS", [6, 6, 7, 8, 8, 9, 10, 11, 13, 14, 17]),
    ("Verdana", [7, 8, 8, 10, 10, 11, 12, 13, 15, 17, 20]),
    ("Aptos Narrow", ARIAL),
];

const ARIAL: [u8; 11] = [6, 7, 7, 8, 9, 9, 11, 12, 13, 15, 18];

/// Pixels of the widest digit of `font`, the workbook's default.
pub(crate) fn digit_width(font: &Font) -> f64 {
    let row = DIGITS
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(&font.name));
    let row = row.map_or(&ARIAL, |(_, row)| row);
    let size = if font.size.is_finite() {
        font.size
    } else {
        11.0
    };
    match SIZES.iter().position(|s| (s - size).abs() < 0.01) {
        Some(at) => f64::from(row[at]),
        // In proportion to the largest one known.
        None => (f64::from(row[10]) / SIZES[10] * size).round().max(1.0),
    }
}

/// The width (characters, as files give them) of columns the file gives
/// none: `base` digits and their padding, up to a multiple of 8 pixels.
pub(crate) fn default_width(base: f64, digit: f64) -> f64 {
    let padding = 2.0 * (digit / 4.0).ceil() + 1.0;
    let px = ((base * digit + padding) / 8.0).ceil() * 8.0;
    (px / digit * 256.0).trunc() / 256.0
}

/// Pixels of a column `chars` wide, before they are cut to whole ones.
pub(crate) fn pixels(chars: f64, digit: f64) -> f64 {
    (256.0 * chars + (128.0 / digit).trunc()) / 256.0 * digit
}

#[cfg(test)]
mod tests {
    use super::*;

    fn font(name: &str, size: f64) -> Font {
        Font {
            name: name.into(),
            size,
            ..Font::default()
        }
    }

    /// Excel's pixels of an empty workbook's columns, by its Normal font.
    #[test]
    fn default_columns_as_in_excel() {
        for (name, size, digit, px) in [
            ("Calibri", 11.0, 7.0, 64.0),
            ("Aptos Narrow", 11.0, 8.0, 72.0),
            ("Aptos Narrow", 12.0, 9.0, 80.0),
            ("arial", 10.0, 7.0, 64.0),
            ("Arial", 14.0, 11.0, 96.0),
            ("Times New Roman", 10.0, 6.0, 56.0),
            ("Verdana", 11.0, 10.0, 88.0),
            ("Verdana", 14.0, 12.0, 104.0),
            ("No Such Font", 11.0, 8.0, 72.0),
        ] {
            let d = digit_width(&font(name, size));
            assert_eq!(d, digit, "{name} {size}");
            assert_eq!(pixels(default_width(8.0, d), d).trunc(), px, "{name}");
        }
        assert_eq!(default_width(8.0, 7.0), crate::drawing::DEFAULT_SIZES.1);
        assert_eq!(digit_width(&font("Arial", 48.0)), 36.0);
    }
}
