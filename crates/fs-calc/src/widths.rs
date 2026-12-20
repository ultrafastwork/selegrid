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

/// What Excel 16 makes of the default font on paper, at 600 dpi: for each of
/// [`SIZES`], the default row's height on screen (pixels) and on paper, and
/// the widest digit's width on paper. Asked of it font by font, from its PDFs.
type OnPaper = (u8, u16, u8);
const ON_PAPER: [(&str, [OnPaper; 11]); 24] = [
    (
        "Arial",
        [
            (15, 85, 37),
            (16, 93, 42),
            (17, 103, 46),
            (19, 114, 51),
            (20, 123, 56),
            (22, 132, 60),
            (24, 143, 65),
            (27, 161, 74),
            (31, 181, 83),
            (34, 200, 93),
            (40, 238, 111),
        ],
    ),
    (
        "Arial Narrow",
        [
            (17, 86, 31),
            (18, 97, 34),
            (17, 106, 38),
            (22, 116, 42),
            (21, 126, 46),
            (23, 137, 49),
            (24, 143, 53),
            (27, 163, 61),
            (31, 183, 68),
            (34, 200, 76),
            (40, 236, 91),
        ],
    ),
    (
        "Bahnschrift",
        [
            (14, 89, 38),
            (15, 98, 43),
            (17, 108, 47),
            (19, 118, 52),
            (20, 128, 57),
            (22, 137, 61),
            (24, 148, 67),
            (26, 167, 76),
            (30, 188, 85),
            (34, 208, 95),
            (40, 248, 114),
        ],
    ),
    (
        "Book Antiqua",
        [
            (17, 91, 34),
            (18, 100, 38),
            (18, 110, 42),
            (22, 120, 46),
            (21, 131, 50),
            (23, 141, 54),
            (25, 150, 59),
            (28, 172, 67),
            (31, 193, 75),
            (35, 215, 84),
            (42, 256, 100),
        ],
    ),
    (
        "Calibri",
        [
            (15, 90, 34),
            (16, 99, 38),
            (17, 109, 42),
            (20, 121, 47),
            (21, 130, 51),
            (23, 140, 55),
            (25, 150, 59),
            (28, 171, 67),
            (31, 191, 76),
            (35, 212, 85),
            (42, 252, 101),
        ],
    ),
    (
        "Calibri Light",
        [
            (15, 90, 34),
            (16, 99, 38),
            (17, 109, 42),
            (20, 121, 47),
            (21, 130, 51),
            (23, 140, 55),
            (25, 150, 59),
            (28, 171, 67),
            (31, 191, 76),
            (35, 212, 85),
            (42, 252, 101),
        ],
    ),
    (
        "Cambria",
        [
            (14, 87, 37),
            (16, 96, 42),
            (17, 105, 46),
            (19, 115, 51),
            (21, 125, 55),
            (22, 135, 60),
            (24, 145, 65),
            (27, 164, 74),
            (30, 184, 83),
            (34, 204, 92),
            (40, 242, 111),
        ],
    ),
    (
        "Candara",
        [
            (15, 90, 37),
            (16, 99, 41),
            (17, 109, 46),
            (20, 121, 51),
            (21, 130, 55),
            (23, 140, 60),
            (25, 150, 65),
            (28, 171, 73),
            (31, 191, 83),
            (35, 212, 92),
            (42, 252, 110),
        ],
    ),
    (
        "Century Gothic",
        [
            (18, 91, 37),
            (19, 99, 42),
            (18, 108, 46),
            (22, 119, 51),
            (23, 128, 55),
            (22, 142, 60),
            (24, 151, 65),
            (26, 169, 74),
            (32, 193, 83),
            (35, 212, 93),
            (41, 252, 111),
        ],
    ),
    (
        "Consolas",
        [
            (15, 87, 37),
            (16, 96, 41),
            (17, 105, 46),
            (20, 116, 51),
            (21, 125, 55),
            (22, 134, 59),
            (25, 145, 64),
            (27, 163, 73),
            (31, 184, 82),
            (35, 204, 92),
            (41, 242, 110),
        ],
    ),
    (
        "Constantia",
        [
            (15, 90, 37),
            (16, 99, 41),
            (17, 109, 45),
            (20, 121, 50),
            (21, 130, 55),
            (23, 140, 59),
            (25, 150, 64),
            (28, 171, 73),
            (31, 191, 82),
            (35, 212, 91),
            (42, 252, 109),
        ],
    ),
    (
        "Corbel",
        [
            (15, 90, 35),
            (16, 99, 39),
            (17, 109, 44),
            (20, 121, 48),
            (21, 130, 52),
            (23, 140, 57),
            (25, 150, 61),
            (28, 171, 70),
            (31, 191, 79),
            (35, 212, 88),
            (42, 252, 105),
        ],
    ),
    (
        "Courier New",
        [
            (15, 79, 40),
            (16, 88, 45),
            (18, 96, 50),
            (20, 107, 55),
            (21, 115, 60),
            (23, 124, 65),
            (25, 133, 70),
            (28, 151, 80),
            (32, 167, 90),
            (35, 187, 100),
            (42, 223, 120),
        ],
    ),
    (
        "Franklin Gothic Book",
        [
            (17, 93, 39),
            (17, 102, 44),
            (18, 112, 49),
            (21, 124, 54),
            (22, 134, 59),
            (23, 140, 63),
            (26, 155, 69),
            (28, 176, 78),
            (32, 197, 88),
            (36, 218, 98),
            (40, 259, 117),
        ],
    ),
    (
        "Garamond",
        [
            (15, 84, 31),
            (16, 93, 35),
            (17, 102, 39),
            (20, 111, 43),
            (21, 120, 47),
            (22, 129, 51),
            (25, 140, 55),
            (28, 158, 62),
            (31, 176, 70),
            (35, 196, 78),
            (41, 233, 94),
        ],
    ),
    (
        "Georgia",
        [
            (15, 85, 41),
            (16, 94, 46),
            (17, 104, 51),
            (19, 113, 56),
            (20, 122, 61),
            (22, 132, 66),
            (24, 141, 72),
            (27, 160, 82),
            (31, 180, 92),
            (34, 198, 102),
            (40, 235, 123),
        ],
    ),
    (
        "Microsoft Sans Serif",
        [
            (14, 84, 37),
            (17, 93, 42),
            (17, 103, 46),
            (19, 112, 51),
            (21, 121, 56),
            (22, 130, 60),
            (25, 140, 65),
            (27, 160, 74),
            (31, 178, 83),
            (33, 197, 93),
            (41, 234, 111),
        ],
    ),
    (
        "MS Sans Serif",
        [
            (14, 85, 37),
            (14, 93, 42),
            (17, 103, 46),
            (17, 114, 51),
            (21, 123, 56),
            (21, 132, 60),
            (26, 143, 65),
            (26, 161, 74),
            (31, 181, 83),
            (33, 200, 93),
            (41, 238, 111),
        ],
    ),
    (
        "Segoe UI",
        [
            (14, 102, 36),
            (16, 114, 40),
            (19, 124, 45),
            (22, 138, 50),
            (23, 148, 54),
            (25, 162, 58),
            (27, 171, 63),
            (34, 192, 72),
            (35, 218, 81),
            (41, 241, 90),
            (50, 287, 108),
        ],
    ),
    (
        "Tahoma",
        [
            (14, 89, 37),
            (15, 98, 41),
            (17, 108, 45),
            (19, 119, 50),
            (20, 129, 55),
            (22, 138, 59),
            (24, 149, 64),
            (26, 168, 73),
            (30, 189, 82),
            (34, 209, 91),
            (40, 249, 109),
        ],
    ),
    (
        "Times New Roman",
        [
            (15, 87, 34),
            (16, 96, 38),
            (17, 106, 42),
            (20, 116, 46),
            (21, 126, 50),
            (22, 136, 54),
            (25, 145, 59),
            (27, 165, 67),
            (31, 184, 75),
            (35, 203, 84),
            (41, 241, 100),
        ],
    ),
    (
        "Trebuchet MS",
        [
            (18, 92, 35),
            (20, 103, 39),
            (20, 113, 44),
            (22, 124, 48),
            (24, 133, 52),
            (24, 142, 57),
            (25, 154, 61),
            (28, 174, 70),
            (31, 195, 79),
            (37, 216, 88),
            (41, 258, 105),
        ],
    ),
    (
        "Verdana",
        [
            (14, 88, 43),
            (15, 100, 48),
            (17, 108, 53),
            (19, 122, 58),
            (20, 129, 64),
            (21, 141, 69),
            (24, 150, 74),
            (26, 169, 85),
            (30, 189, 95),
            (33, 210, 106),
            (39, 249, 127),
        ],
    ),
    (
        "Aptos Narrow",
        [
            (15, 85, 37),
            (16, 93, 42),
            (17, 103, 46),
            (19, 114, 51),
            (20, 123, 56),
            (22, 132, 60),
            (24, 143, 65),
            (27, 161, 74),
            (31, 181, 83),
            (34, 200, 93),
            (40, 238, 111),
        ],
    ),
];

/// How a sheet's lines come out on paper: Excel fits them to the printer's
/// version of the default font, so rows print a little lower and columns
/// wider or narrower than on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaperSizes {
    /// 600ths of an inch to a pixel of a row's height, and of a column's
    /// width. Row heights are cut to whole ones, widths rounded.
    pub row: f64,
    pub col: f64,
    /// The widest digit and the default row, in 600ths of an inch.
    pub digit: f64,
    pub line: f64,
}

impl Default for PaperSizes {
    fn default() -> Self {
        on_paper(&Font::default())
    }
}

/// [`PaperSizes`] of a workbook whose default font is `font`.
pub(crate) fn on_paper(font: &Font) -> PaperSizes {
    let row = ON_PAPER
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(&font.name));
    let row = &row.unwrap_or(&ON_PAPER[0]).1;
    let size = if font.size.is_finite() {
        font.size.max(1.0)
    } else {
        11.0
    };
    // The nearest size that is known.
    let far = |s: &f64| (s - size).abs();
    let at = (0..SIZES.len())
        .min_by(|a, b| far(&SIZES[*a]).total_cmp(&far(&SIZES[*b])))
        .unwrap_or(3);
    let (px, line, digit) = row[at];
    let known = digit_width(&Font {
        size: SIZES[at],
        ..font.clone()
    });
    let col = f64::from(digit) / known;
    PaperSizes {
        row: f64::from(line) / f64::from(px),
        col,
        digit: col * digit_width(font),
        line: f64::from(line) * size / SIZES[at],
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

    #[test]
    fn lines_on_paper_as_in_excel() {
        let calibri = on_paper(&font("Calibri", 11.0));
        assert!((calibri.row * 20.0 - 121.0).abs() < 1e-9);
        assert!((calibri.col * 7.0 - 47.0).abs() < 1e-9);
        assert!((calibri.digit - 47.0).abs() < 1e-9 && (calibri.line - 121.0).abs() < 1e-9);
        // Aptos isn't on this PC: as Arial, like its digits.
        assert_eq!(
            on_paper(&font("Aptos Narrow", 11.0)),
            on_paper(&font("Arial", 11.0))
        );
        assert!(on_paper(&font("Nowhere", 48.0)).line > 400.0);
    }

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
