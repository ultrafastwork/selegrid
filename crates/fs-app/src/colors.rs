//! The app's colors, in light and dark appearance: Supabase's palette.
//!
//! The values are those of supabase/supabase `packages/ui/build/css`
//! (`themes/light.css`, `themes/dark.css` and the formulas of
//! `source/semantic.css`, at commit 34a4596), worked out to plain RGB; their
//! names there are in the comments. Where a spreadsheet needs more contrast
//! than their page does, the next stronger value of the same scale is used.
//!
//! Colors of a workbook never come from here, and neither does paper.

use nsh_base::Theme;
use nsh_core::element::Tokens;
use nsh_core::prelude::*;

/// A color as 0xRRGGBB in light and in dark appearance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pair {
    pub light: u32,
    pub dark: u32,
}

const fn pair(light: u32, dark: u32) -> Pair {
    Pair { light, dark }
}

impl From<Pair> for AdaptiveColor {
    fn from(p: Pair) -> Self {
        AdaptiveColor::rgb(p.light, p.dark)
    }
}

/// `background`: windows and pages.
pub const BACKGROUND: Pair = pair(0xFD_FDFD, 0x13_1413);
/// `foreground`: text.
pub const TEXT: Pair = pair(0x03_0303, 0xED_EFEE);
/// `muted-foreground`: secondary text.
pub const TEXT_MUTED: Pair = pair(0x46_4646, 0xBC_BDBC);
/// The title bar, the tabs and behind the ribbon's panels (`accent` in
/// light, where the canvas must be darker than a white panel).
pub const CHROME: Pair = pair(0xF3_F3F3, 0x13_1413);
/// A group of the ribbon (`card` in light, `secondary` in dark).
pub const PANEL: Pair = pair(0xFF_FFFF, 0x1E_201F);
/// `muted`: quiet strips, as the status bar.
pub const MUTED: Pair = pair(0xF7_F7F7, 0x1A_1B1A);
/// `popover`: what floats over the window.
pub const POPOVER: Pair = pair(0xFF_FFFF, 0x1B_1D1C);
/// Under the pointer, and the chosen row of a list.
pub const HOVER: Pair = pair(0xE9_E9E9, 0x2C_2E2D);
/// `input`: the lines of boxes and between areas.
pub const LINE: Pair = pair(0xD9_D9D9, 0x30_3231);
/// The green: `primary` in light, `brand-default` in dark.
pub const GREEN: Pair = pair(0x0E_7E4E, 0x3E_CF8E);
/// Text on [`GREEN`].
pub const ON_GREEN: Pair = pair(0xFB_FDFC, 0x13_1413);
/// `primary-bright`: the edge of the box being typed in.
pub const RING: Pair = pair(0x30_BA79, 0x3E_CF8E);
/// A button that is on (`brand-200`, `brand-500`).
pub const PRESSED: Pair = pair(0xD3_F8E2, 0x00_6239);
/// The same under the pointer (`brand-300`, `brand-400`), and the edge of a
/// window's main button (`brand-default` over it).
pub const PRESSED_HOVER: Pair = pair(0xA9_F1CA, 0x00_3A21);
pub const PRIMARY_EDGE: Pair = pair(0x7F_D9AC, 0x1B_8B5C);
/// `destructive`, a little lighter in dark, to read under the pointer too.
pub const DESTRUCTIVE: Pair = pair(0xAB_413E, 0xE8_7766);
/// A key tip, and its letters.
pub const BADGE: Pair = pair(0x2B_2D2C, 0xED_EFEE);
pub const BADGE_TEXT: Pair = pair(0xFD_FDFD, 0x13_1413);

/// The cells, their lines and the headers.
pub const CELLS: Pair = pair(0xFF_FFFF, 0x13_1413);
pub const GRIDLINE: Pair = pair(0xE2_E2E2, 0x30_3231);
pub const HEADER: Pair = pair(0xF7_F7F7, 0x1B_1D1C);
pub const HEADER_LINE: Pair = pair(0xD9_D9D9, 0x39_3A39);
/// Headers of lines with selected cells (`brand-200`, `brand-400`), and of
/// lines selected whole (`brand-300`, `brand-500`).
pub const HEADER_SELECTED: Pair = pair(0xD3_F8E2, 0x00_3A21);
pub const HEADER_FULL: Pair = pair(0xA9_F1CA, 0x00_6239);
pub const HEADER_SELECTED_TEXT: Pair = pair(0x09_5737, 0x85_E0B6);
/// Row numbers of a filtered list, as Excel's blue ones.
pub const HEADER_FILTERED_TEXT: Pair = pair(0x1A_52A6, 0xAF_CFFF);
/// The buttons drawn in cells.
pub const BUTTON: Pair = pair(0xF7_F7F7, 0x1E_201F);
pub const BUTTON_FRAME: Pair = pair(0xB3_B3B3, 0x50_5150);
pub const FROZEN_LINE: Pair = pair(0x9B_9B9B, 0x6A_6C6B);
pub const PAGE_BREAK: Pair = pair(0x69_6969, 0x98_9A99);
pub const PICTURE_FRAME: Pair = pair(0x8A_8A8A, 0x98_9A99);

/// NSH's design tokens (what `nsh_base::theme()` reads) in these colors.
const TOKENS: [(&str, Pair); 19] = [
    ("background", BACKGROUND),
    ("foreground", TEXT),
    ("card", PANEL),
    ("card-foreground", TEXT),
    ("popover", POPOVER),
    ("popover-foreground", TEXT),
    ("primary", GREEN),
    ("primary-foreground", ON_GREEN),
    ("secondary", PANEL),
    ("secondary-foreground", TEXT),
    ("muted", MUTED),
    ("muted-foreground", TEXT_MUTED),
    ("accent", HOVER),
    ("accent-foreground", TEXT),
    ("destructive", DESTRUCTIVE),
    ("border", LINE),
    ("input", LINE),
    ("ring", RING),
    ("selection", PRESSED),
];

/// The tokens the window is made with, so it never shows other colors.
pub fn tokens() -> Tokens {
    let mut tokens = Theme::default().into_tokens();
    for (name, color) in TOKENS {
        tokens.set_color(name, color.into());
    }
    tokens
}

/// How bright a color looks, 0 to 1 (WCAG's relative luminance).
pub fn luminance(rgb: u32) -> f64 {
    let part = |shift: u32| {
        let c = f64::from((rgb >> shift) & 0xff) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
}

/// The contrast of two colors, 1 to 21 (WCAG's).
pub fn contrast(a: u32, b: u32) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(what: &str, over: Pair, under: Pair, enough: f64) {
        for (mode, a, b) in [
            ("light", over.light, under.light),
            ("dark", over.dark, under.dark),
        ] {
            let c = contrast(a, b);
            assert!(
                c >= enough,
                "{what}, {mode}: {a:06x} on {b:06x} is {c:.2}, not {enough}"
            );
        }
    }

    #[test]
    fn every_text_reads_on_what_it_lies_on() {
        let surfaces = [
            ("background", BACKGROUND),
            ("chrome", CHROME),
            ("panel", PANEL),
            ("muted", MUTED),
            ("popover", POPOVER),
            ("hover", HOVER),
            ("cells", CELLS),
        ];
        for (name, surface) in surfaces {
            check(&format!("text on {name}"), TEXT, surface, 4.5);
            check(&format!("muted text on {name}"), TEXT_MUTED, surface, 4.5);
        }
        check("text on a button that is on", TEXT, PRESSED, 4.5);
        check("text on a main button", TEXT, PRESSED_HOVER, 4.5);
        check("the active tab", GREEN, CHROME, 4.5);
        check("text on green", ON_GREEN, GREEN, 4.5);
        for surface in [BACKGROUND, POPOVER, HOVER] {
            check("a warning", DESTRUCTIVE, surface, 4.5);
        }
        check("a key tip", BADGE_TEXT, BADGE, 4.5);
        check("headers", TEXT_MUTED, HEADER, 4.5);
        for header in [HEADER_SELECTED, HEADER_FULL] {
            check("selected headers", HEADER_SELECTED_TEXT, header, 4.5);
        }
        for header in [HEADER, HEADER_SELECTED, HEADER_FULL] {
            check("filtered rows", HEADER_FILTERED_TEXT, header, 4.5);
        }
        check("the mark of a cell's button", TEXT_MUTED, BUTTON, 4.5);
    }

    #[test]
    fn lines_that_matter_stand_out() {
        check("the selection", GREEN, CELLS, 3.0);
        check("a page break", PAGE_BREAK, CELLS, 3.0);
        check("a picture's frame", PICTURE_FRAME, CELLS, 3.0);
    }

    #[test]
    fn nsh_draws_with_these_colors() {
        let tokens = tokens();
        for (name, color) in TOKENS {
            assert_eq!(tokens.color(name), Some(color.into()), "{name}");
        }
    }
}
