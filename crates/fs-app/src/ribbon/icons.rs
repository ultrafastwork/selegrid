//! The app's icons: our own 16 × 16 line drawings as SVG. Lines use
//! `currentColor` (the text color, so they follow light and dark); accents
//! are mid-tones that read on both. NSH draws them at device pixels, so
//! they stay sharp at any scale.

use fs_core::format::BorderPreset;
use nsh_core::element::ImageSrc;

/// Accents that read on white and on near-black.
const BLUE: &str = "#2F86D9";
const ORANGE: &str = "#E08A2B";
const RED: &str = "#DB4A45";
const GREEN: &str = "#2FA05E";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    Save,
    Undo,
    Redo,
    Paste,
    Cut,
    Copy,
    Painter,
    FontColor,
    GrowFont,
    ShrinkFont,
    Bold,
    Italic,
    Underline,
    Strike,
    Borders,
    FillColor,
    AlignTop,
    AlignMiddle,
    AlignBottom,
    AlignLeft,
    AlignCenter,
    AlignRight,
    Orientation,
    IndentLess,
    IndentMore,
    Wrap,
    Merge,
    Percent,
    Currency,
    Comma,
    MoreDecimals,
    FewerDecimals,
    Styles,
    Conditional,
    InsertCells,
    DeleteCells,
    FormatCells,
    AutoSum,
    FillDown,
    Clear,
    SortFilter,
    SortUp,
    SortDown,
    Sort,
    Filter,
    ClearFilter,
    Reapply,
    Pictures,
    ColumnChart,
    LineChart,
    PieChart,
    ScatterChart,
    ChartElement,
    SelectData,
    Validation,
    Find,
    Function,
    Financial,
    Logical,
    TextFunctions,
    DateTime,
    Lookup,
    Math,
    MoreFunctions,
    Names,
    Freeze,
    Gridlines,
    Headings,
    Zeros,
    Zoom,
    Zoom100,
    ZoomSelection,
    ShowFormulas,
    PageSetup,
    Margins,
    PageWay,
    Paper,
    PrintArea,
    Breaks,
    PrintTitles,
    PagesWide,
    PagesTall,
    PageScale,
    Print,
    Pdf,
    New,
    Open,
    SaveAs,
    Exit,
    Back,
    More,
    Collapse,
    Expand,
}

/// A line: `d` in the text color.
fn line(d: &str) -> String {
    format!(r#"<path d="{d}"/>"#)
}

/// A line in `color`.
fn accent(color: &str, d: &str) -> String {
    format!(r#"<path d="{d}" stroke="{color}"/>"#)
}

/// A filled shape without an outline.
fn solid(color: &str, d: &str) -> String {
    format!(r#"<path d="{d}" fill="{color}" stroke="none"/>"#)
}

/// A bold line.
fn thick(d: &str, width: f32) -> String {
    format!(r#"<path d="{d}" stroke-width="{width}"/>"#)
}

/// Four text lines: each from x to x at y = 3, 6.5, 10, 13.5.
fn text_lines(spans: [(f32, f32); 4]) -> String {
    let mut d = String::new();
    for (i, (a, b)) in spans.iter().enumerate() {
        let y = 3.0 + 3.5 * i as f32;
        d.push_str(&format!("M{a} {y}H{b}"));
    }
    line(&d)
}

fn svg(body: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"#
    )
}

/// A square of `rgb` with a gray edge, for color menus. Pixels, as
/// Windows' menus draw SVG icons in the text's color.
pub fn swatch(rgb: u32) -> ImageSrc {
    swatch_of(&[rgb])
}

/// The colors of a color scale, the highest on top.
pub fn swatch_of(colors: &[u32]) -> ImageSrc {
    const SIDE: usize = 16;
    let mut pixels = Vec::with_capacity(SIDE * SIDE * 4);
    for y in 0..SIDE {
        let rgb = colors
            .get((SIDE - 1 - y) * colors.len() / SIDE)
            .copied()
            .unwrap_or_default();
        let [_, r, g, b] = rgb.to_be_bytes();
        for x in 0..SIDE {
            let edge = x == 0 || y == 0 || x == SIDE - 1 || y == SIDE - 1;
            pixels.extend(if edge {
                [0x80, 0x80, 0x80, 0xFF]
            } else {
                [r, g, b, 0xFF]
            });
        }
    }
    ImageSrc::rgba(SIDE as u32, SIDE as u32, pixels)
}

/// The small ▾ beside a button that opens a menu.
pub fn chevron() -> String {
    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><path d="M1.5 3L4 5.5L6.5 3"/></svg>"#
        .to_owned()
}

/// Fill Color or Font Color with the last color (0xRRGGBB) as its bar;
/// `None`: an empty bar (no fill) or the text color (automatic).
pub fn with_color_bar(icon: Icon, rgb: Option<u32>) -> String {
    let bar = match (rgb, icon) {
        (Some(rgb), _) => format!(
            r##"<path d="M2 12.6H14V15H2Z" fill="#{rgb:06X}" stroke="currentColor" stroke-width="0.4"/>"##
        ),
        (None, Icon::FontColor) => solid("currentColor", "M2 12.6H14V15H2Z"),
        (None, _) => r#"<path d="M2.3 12.8H13.7V14.8H2.3Z" stroke-width="0.6"/>"#.to_owned(),
    };
    let drawing = match icon {
        Icon::FillColor => [
            line("M7 1.6L12 6.6L7.3 11.3L2.3 6.3Z"),
            line("M4.6 4L7 1.6"),
            solid(BLUE, "M13.4 7.2C14.5 8.8 14.8 9.4 14.8 10A1.3 1.3 0 0 1 12.1 10C12.1 9.4 12.4 8.8 13.4 7.2Z"),
        ]
        .concat(),
        _ => thick("M4 10.6L8 1.6L12 10.6M5.4 7.6H10.6", 1.4),
    };
    svg(&(drawing + &bar))
}

/// The Borders button showing what its main part draws.
pub fn borders(preset: BorderPreset) -> String {
    use BorderPreset as P;
    const TOP: &str = "M2 2.5H14";
    const BOTTOM: &str = "M2 13.5H14";
    const LEFT: &str = "M2.5 2V14";
    const RIGHT: &str = "M13.5 2V14";
    const INNER: &str = "M8 2V14M2 8H14";
    const ALL_SIDES: &str = "M2.5 2.5H13.5V13.5H2.5Z";
    let (thin, heavy): (Vec<&str>, Vec<&str>) = match preset {
        P::Bottom => (vec![BOTTOM], vec![]),
        P::Top => (vec![TOP], vec![]),
        P::Left => (vec![LEFT], vec![]),
        P::Right => (vec![RIGHT], vec![]),
        P::None => (vec![], vec![]),
        P::All => (vec![ALL_SIDES, INNER], vec![]),
        P::Outside => (vec![ALL_SIDES], vec![]),
        P::ThickOutside => (vec![], vec![ALL_SIDES]),
        P::BottomDouble => (vec!["M2 12H14", "M2 14.2H14"], vec![]),
        P::ThickBottom => (vec![], vec![BOTTOM]),
        P::TopAndBottom => (vec![TOP, BOTTOM], vec![]),
        P::TopAndThickBottom => (vec![TOP], vec![BOTTOM]),
        P::TopAndDoubleBottom => (vec![TOP, "M2 12H14", "M2 14.2H14"], vec![]),
    };
    let grid = r#"<path d="M2.5 2.5H13.5V13.5H2.5ZM8 2.5V13.5M2.5 8H13.5" stroke-width="0.9" stroke-opacity="0.35" stroke-dasharray="0.1 1.9"/>"#;
    let mut body = grid.to_owned();
    for d in thin {
        body += &thick(d, 1.3);
    }
    for d in heavy {
        body += &thick(d, 2.2);
    }
    svg(&body)
}

/// A over Z (or Z over A) with an arrow down.
fn sorted(up: bool) -> String {
    let (a, z) = if up { (0.0, 7.2) } else { (7.2, 0.0) };
    let a = format!(
        "M1.8 {}L4 {}L6.2 {}M2.6 {}H5.4",
        6.6 + a,
        1.6 + a,
        6.6 + a,
        5.0 + a
    );
    let z = format!("M2 {}H6L2 {}H6", 1.8 + z, 6.6 + z);
    line(&(a + &z)) + &accent(BLUE, "M11.4 2V13.6M8.8 11L11.4 13.6L14 11")
}

/// The icon's SVG.
pub fn markup(icon: Icon) -> String {
    let body = match icon {
        Icon::Save => [
            line("M2.5 2.5H11.2L13.5 4.8V13.5H2.5Z"),
            accent(BLUE, "M5 2.8V6H10V2.8"),
            line("M4.8 13.2V9.2H11.2V13.2"),
        ]
        .concat(),
        Icon::Undo => {
            accent(BLUE, "M5.6 2.6L2.4 5.8L5.6 9") + &line("M2.8 5.8H9.6A3.8 3.8 0 0 1 9.6 13.4H6")
        }
        Icon::Redo => {
            accent(BLUE, "M10.4 2.6L13.6 5.8L10.4 9")
                + &line("M13.2 5.8H6.4A3.8 3.8 0 0 0 6.4 13.4H10")
        }
        Icon::Paste => [
            accent(ORANGE, "M5 3H3V14H6.2M10 3H12V5.2"),
            accent(ORANGE, "M5.4 1.8H9.6V4.2H5.4Z"),
            line("M7.6 6.6H13.6V14.4H7.6Z"),
            line("M9.2 9H12M9.2 11.4H12"),
        ]
        .concat(),
        Icon::Cut => {
            line("M4.6 1.8L10.2 11M11.4 1.8L5.8 11")
                + &format!(
                    r#"<circle cx="4.4" cy="12.4" r="1.9" stroke="{BLUE}"/><circle cx="11.6" cy="12.4" r="1.9" stroke="{BLUE}"/>"#
                )
        }
        Icon::Copy => {
            line("M5.5 4.6V1.8H13.2V10.6H10.6") + &accent(BLUE, "M2.8 5.2H10.2V14.2H2.8Z")
        }
        Icon::Painter => [
            line("M3 2.2H12V5.6H3Z"),
            line("M12 3.8H14V7.8H8V10"),
            solid(ORANGE, "M6.7 10H9.3V14.6H6.7Z"),
        ]
        .concat(),
        Icon::FontColor => thick("M3.6 13L8 2.6L12.4 13M5.2 9.4H10.8", 1.4),
        Icon::GrowFont => {
            thick("M1.6 13.4L5.8 3.4L10 13.4M3 10H8.6", 1.3)
                + &accent(BLUE, "M10.4 4.4L12.4 2.2L14.4 4.4")
        }
        Icon::ShrinkFont => {
            thick("M2.8 13.4L6 5.8L9.2 13.4M3.9 10.8H8.1", 1.3)
                + &accent(BLUE, "M10.4 2.4L12.4 4.6L14.4 2.4")
        }
        Icon::Bold => thick(
            "M5 2.8H8.6A2.5 2.5 0 0 1 8.6 7.8H5ZM5 7.8H9.2A2.7 2.7 0 0 1 9.2 13.2H5Z",
            1.9,
        ),
        Icon::Italic => thick("M6.8 2.8H11.4M4.6 13.2H9.2M9.2 2.8L6.8 13.2", 1.2),
        Icon::Underline => {
            thick("M4.6 2.2V7.4A3.4 3.4 0 0 0 11.4 7.4V2.2", 1.3) + &line("M3.6 13.6H12.4")
        }
        Icon::Strike => {
            thick(
                "M11.4 4.4A3.4 2.4 0 0 0 8 2.4C5.8 2.4 4.6 3.5 4.6 4.9C4.6 6 5.3 6.8 6.4 7.2M10 9C11 9.5 11.6 10.2 11.6 11.2C11.6 12.7 10.2 13.6 8 13.6A3.7 2.6 0 0 1 4.2 11.4",
                1.2,
            ) + &line("M2.2 8H13.8")
        }
        Icon::Borders => return borders(BorderPreset::Bottom),
        Icon::FillColor => return with_color_bar(Icon::FillColor, Some(0xFF_FF_00)),
        Icon::AlignTop => line("M2.5 2.5H13.5") + &line("M4.5 5.6H11.5M4.5 8.6H11.5"),
        Icon::AlignMiddle => {
            line("M4.5 3.4H11.5M4.5 12.6H11.5") + &line("M2.5 6.5H13.5M2.5 9.5H13.5")
        }
        Icon::AlignBottom => line("M2.5 13.5H13.5") + &line("M4.5 7.4H11.5M4.5 10.4H11.5"),
        Icon::AlignLeft => text_lines([(2.5, 13.5), (2.5, 9.5), (2.5, 13.5), (2.5, 9.5)]),
        Icon::AlignCenter => text_lines([(2.5, 13.5), (4.5, 11.5), (2.5, 13.5), (4.5, 11.5)]),
        Icon::AlignRight => text_lines([(2.5, 13.5), (6.5, 13.5), (2.5, 13.5), (6.5, 13.5)]),
        Icon::Orientation => [
            line("M2.6 10.4L6.8 3.2L8.4 8.8M4.2 7.7L8 7.4"),
            accent(BLUE, "M6.4 13.8L13.4 6.8M10.4 6.6H13.6V9.8"),
        ]
        .concat(),
        Icon::IndentLess => {
            line("M2.5 2.8H13.5M8.5 6.3H13.5M8.5 9.8H13.5M2.5 13.3H13.5")
                + &accent(BLUE, "M6.4 8H2.4M4.2 6.2L2.4 8L4.2 9.8")
        }
        Icon::IndentMore => {
            line("M2.5 2.8H13.5M8.5 6.3H13.5M8.5 9.8H13.5M2.5 13.3H13.5")
                + &accent(BLUE, "M2.4 8H6.4M4.6 6.2L6.4 8L4.6 9.8")
        }
        Icon::Wrap => {
            line("M2.5 3.2H13.5M2.5 12.8H5.5")
                + &accent(BLUE, "M2.5 8H11.4A2.4 2.4 0 0 1 11.4 12.8H8M9.8 10.9L7.9 12.8L9.8 14.7")
        }
        Icon::Merge => [
            line("M2 2.5H14V13.5H2Z"),
            line("M8 2.5V4.6M8 11.4V13.5"),
            accent(BLUE, "M4 8H12M5.6 6.4L4 8L5.6 9.6M10.4 6.4L12 8L10.4 9.6"),
        ]
        .concat(),
        Icon::Percent => {
            line("M12.6 3L3.4 13")
                + r#"<circle cx="4.8" cy="4.8" r="2.2"/><circle cx="11.2" cy="11.2" r="2.2"/>"#
        }
        Icon::Currency => [
            accent(GREEN, "M1.8 3.4H14.2V10H1.8Z"),
            r#"<circle cx="8" cy="6.7" r="1.7"/>"#.to_owned(),
            line("M3.4 12.2H12.6M4.8 14.2H11.2"),
        ]
        .concat(),
        Icon::Comma => {
            solid(
                "currentColor",
                "M8 6.4A2.1 2.1 0 0 1 10.2 8.6C10.2 11 8.8 12.8 6.6 13.8L6 12.8C7.4 12 8 11.2 8 10.5A2.1 2.1 0 0 1 8 6.4Z",
            )
        }
        Icon::MoreDecimals => decimals(true),
        Icon::FewerDecimals => decimals(false),
        Icon::Conditional => [
            format!(
                r#"<path d="M2 2.5H8V6.2H2Z" fill="{RED}" stroke="none"/><path d="M2 6.2H11V9.8H2Z" fill="{BLUE}" stroke="none"/><path d="M2 9.8H6V13.5H2Z" fill="{GREEN}" stroke="none"/>"#
            ),
            line("M2 2.5H14V13.5H2ZM2 6.2H14M2 9.8H14"),
        ]
        .concat(),
        Icon::Styles => [
            format!(
                r#"<path d="M2 2.5H14V13.5H2Z"/><path d="M2.6 6.2H8V9.8H2.6Z" fill="{GREEN}" stroke="none"/><path d="M8 6.2H13.4V9.8H8Z" fill="{ORANGE}" stroke="none"/>"#
            ),
            line("M2 6.2H14M2 9.8H14M8 2.5V13.5"),
        ]
        .concat(),
        Icon::InsertCells => {
            line("M2 2.2H14V5.4H2ZM6 2.2V5.4M10 2.2V5.4")
                + &accent(GREEN, "M2 7.6H8M2 7.6V13.8H8M11.6 7.6V13.8M8.5 10.7H14.7")
        }
        Icon::DeleteCells => {
            line("M2 2.2H14V5.4H2ZM6 2.2V5.4M10 2.2V5.4M2 7.6H7M2 7.6V13.8H7")
                + &accent(RED, "M9.2 8.2L14 13.4M14 8.2L9.2 13.4")
        }
        Icon::FormatCells => {
            line("M2 5H14V13.8H2ZM2 9.4H14M7 5V13.8")
                + &accent(BLUE, "M2.4 2.2H13.6M3.8 1L2.4 2.2L3.8 3.4M12.2 1L13.6 2.2L12.2 3.4")
        }
        Icon::AutoSum => thick("M12 4.2V2.6H4L8.4 8L4 13.4H12V11.8", 1.4),
        Icon::SortFilter => [
            line("M2.2 2.4H6.2L2.2 7H6.2"),
            line("M2 14L4.2 9L6.4 14M2.8 12.4H5.6"),
            accent(ORANGE, "M8 3H14.6L12.2 6.2V10.4L10.4 11.6V6.2Z"),
        ]
        .concat(),
        Icon::SortUp => sorted(true),
        Icon::SortDown => sorted(false),
        Icon::Sort => {
            line("M2 2.4H6.2L2 7.2H6.2")
                + &line("M2 14L4.1 9L6.2 14M2.8 12.4H5.4")
                + &accent(BLUE, "M9 4H14.4M9 8H13M9 12H11.4")
        }
        Icon::Filter => accent(ORANGE, "M2 2.6H14L9.6 7.6V12.4L6.4 14V7.6Z"),
        Icon::ClearFilter => {
            line("M1.6 2.6H12L8.2 7V11L5.4 12.4V7Z") + &accent(RED, "M10.4 9.8L14.4 13.8M14.4 9.8L10.4 13.8")
        }
        Icon::Validation => {
            line("M2 2.2H11V5.4H2ZM2 7.6H8M2 7.6V10.8H7") + &accent(GREEN, "M8.4 11.4L10.6 13.6L14.4 8.6")
        }
        Icon::Pictures => [
            line("M1.8 2.6H14.2V13.4H1.8Z"),
            format!(r#"<circle cx="5.2" cy="5.8" r="1.3" stroke="{ORANGE}"/>"#),
            accent(GREEN, "M2.4 12L6.2 8.2L8.6 10.6L11 7.6L13.8 10.8"),
        ]
        .concat(),
        Icon::ColumnChart => [
            line("M2 14H14.2"),
            solid(BLUE, "M3 7.4H5.6V13.2H3Z"),
            solid(ORANGE, "M6.8 2.4H9.4V13.2H6.8Z"),
            solid(GREEN, "M10.6 5.2H13.2V13.2H10.6Z"),
        ]
        .concat(),
        Icon::LineChart => {
            line("M2 2V14H14.2")
                + &accent(BLUE, "M3.6 10.8L6.8 6.6L9.6 8.8L13.6 3.6")
                + &accent(ORANGE, "M3.6 12L7.2 10.4L10 11.4L13.6 8")
        }
        Icon::PieChart => [
            line("M7.2 2.8A5.8 5.8 0 1 0 13 8.6H7.2Z"),
            solid(ORANGE, "M9 1.6A5.6 5.6 0 0 1 14.6 7.2H9Z"),
        ]
        .concat(),
        Icon::ScatterChart => [
            line("M2 2V14H14.2"),
            solid(BLUE, "M4.2 9.4H6.2V11.4H4.2ZM7 6H9V8H7ZM11.4 3H13.4V5H11.4Z"),
            solid(ORANGE, "M8.4 10H10.4V12H8.4ZM11 7.4H13V9.4H11Z"),
        ]
        .concat(),
        Icon::ChartElement => [
            line("M2 6.4V14H10M2 14H4"),
            solid(BLUE, "M3.6 9.4H5.6V13H3.6Z"),
            solid(ORANGE, "M6.8 7H8.8V13H6.8Z"),
            accent(GREEN, "M12 2V7.6M9.2 4.8H14.8"),
        ]
        .concat(),
        Icon::SelectData => [
            line("M1.8 2.6H14.2V8M1.8 2.6V13.4H7.4M1.8 6.2H14.2M1.8 9.8H7.4M6 2.6V13.4"),
            solid(BLUE, "M9 10.8H10.6V14H9ZM13.2 11.8H14.8V14H13.2Z"),
            solid(ORANGE, "M11.1 9.4H12.7V14H11.1Z"),
        ]
        .concat(),
        Icon::Reapply => {
            line("M1.6 2.6H11L7.6 6.6V11L5 12.4V6.6Z")
                + &accent(GREEN, "M14 9.6A2.8 2.8 0 1 0 14.2 12M14.2 8.2V10H12.4")
        }
        Icon::FillDown => {
            line("M2.5 2.2H13.5V5.6H2.5Z")
                + &accent(BLUE, "M8 7.4V14M5.2 11.2L8 14L10.8 11.2")
        }
        Icon::Clear => {
            format!(
                r#"<path d="M2.4 9.6L8.8 3.2L13.2 7.6L7.6 13.2H5.4Z"/><path d="M5.6 6.4L10 10.8L7.6 13.2H5.4L2.4 9.6Z" fill="{RED}" fill-opacity="0.75" stroke="none"/>"#
            ) + &line("M5.6 6.4L10 10.8M2.4 9.6L5.4 13.2H13.6")
        }
        Icon::Find => {
            r#"<circle cx="6.6" cy="6.6" r="4.4"/>"#.to_owned()
                + &format!(r#"<path d="M9.9 9.9L14 14" stroke="{BLUE}" stroke-width="2"/>"#)
        }
        Icon::Function => thick(
            "M8.6 3A2 2 0 0 0 5.6 4.8L4.4 11.8A1.9 1.9 0 0 1 1.8 13M3.4 6.8H7.6M9 7.6L13.8 13M13.8 7.6L9 13",
            1.2,
        ),
        Icon::Financial => {
            format!(
                r#"<ellipse cx="8" cy="4" rx="5" ry="1.9" stroke="{GREEN}"/><path d="M3 4V12C3 13 5.2 13.9 8 13.9S13 13 13 12V4" stroke="{GREEN}"/>"#
            ) + &accent(GREEN, "M3 8C3 9 5.2 9.9 8 9.9S13 9 13 8")
        }
        Icon::Logical => book("M5.4 8.2L7.4 10.2L11 5.8"),
        Icon::TextFunctions => book("M5 10.8L8 4.4L11 10.8M6 8.8H10"),
        Icon::DateTime => {
            format!(r#"<circle cx="8" cy="8" r="6"/><path d="M8 4.4V8L10.6 9.6" stroke="{BLUE}" stroke-width="1.4"/>"#)
        }
        Icon::Lookup => [
            line("M2 2.5H14V8M2 2.5V13.5H7M2 6H14M6 2.5V13.5"),
            format!(r#"<circle cx="10.6" cy="10.4" r="2.3" stroke="{BLUE}"/>"#),
            accent(BLUE, "M12.3 12.1L14.2 14"),
        ]
        .concat(),
        Icon::Math => {
            line("M2 8.8L3.6 8L5.6 13L8.2 3H14") + &accent(BLUE, "M8.8 6.6L13.2 11.8M13.2 6.6L8.8 11.8")
        }
        Icon::MoreFunctions => {
            line("M2.5 2.5H13.5V13.5H2.5Z")
                + &format!(
                    r#"<circle cx="5.2" cy="8" r="1" fill="{BLUE}" stroke="none"/><circle cx="8" cy="8" r="1" fill="{BLUE}" stroke="none"/><circle cx="10.8" cy="8" r="1" fill="{BLUE}" stroke="none"/>"#
                )
        }
        Icon::Names => {
            line("M2 4.6H9.4L14 8.6L9.4 12.6H2Z")
                + &format!(r#"<circle cx="9.2" cy="8.6" r="1.1" stroke="{BLUE}"/>"#)
        }
        Icon::Freeze => {
            format!(
                r#"<path d="M2 2.5H14V6H6V13.5H2Z" fill="{BLUE}" fill-opacity="0.55" stroke="none"/>"#
            ) + &line("M2 2.5H14V13.5H2ZM2 6H14M6 2.5V13.5M10 2.5V13.5M2 9.8H14")
        }
        Icon::Gridlines => {
            line("M2 2.5H14V13.5H2Z") + &accent(BLUE, "M2 6.2H14M2 9.8H14M6 2.5V13.5M10 2.5V13.5")
        }
        Icon::Headings => {
            format!(
                r#"<path d="M2 2.5H14V5.8H5.6V13.5H2Z" fill="{BLUE}" fill-opacity="0.55" stroke="none"/>"#
            ) + &line("M2 2.5H14V13.5H2ZM2 5.8H14M5.6 2.5V13.5")
        }
        Icon::Zeros => {
            line("M2 2.5H14V13.5H2Z")
                + &format!(r#"<ellipse cx="8" cy="8" rx="2" ry="3" stroke="{BLUE}" stroke-width="1.3"/>"#)
        }
        Icon::Zoom => lens(""),
        Icon::Zoom100 => {
            line("M3 1.8H9.4L13 5.4V14.2H3ZM9.2 2V5.6H12.8")
                + &accent(BLUE, "M5.2 8.4L6.6 7.4V11.8M8.2 9.6A1.2 2.2 0 0 0 10.6 9.6A1.2 2.2 0 0 0 8.2 9.6")
        }
        Icon::ZoomSelection => lens("M4.6 4.8H8.6V8.4H4.6Z"),
        Icon::ShowFormulas => {
            line("M2 2.5H14V13.5H2ZM2 5.4H14")
                + &accent(BLUE, "M4 8.2H6.4M4 10.4H6.4M8.2 7.6L11.8 11.4M11.8 7.6L8.2 11.4")
        }
        Icon::PageSetup => {
            line("M3 1.8H9.4L13 5.4V14.2H3ZM9.2 2V5.6H12.8") + &accent(BLUE, "M5.4 8.2H10.6M5.4 10.2H10.6M5.4 12.2H8.6")
        }
        Icon::Margins => {
            line("M3 1.8H13V14.2H3Z") + &accent(BLUE, "M5.4 1.8V14.2M10.6 1.8V14.2M3 4.4H13M3 11.6H13")
        }
        Icon::PageWay => {
            line("M2 1.8H7.4V9.6H2Z") + &accent(BLUE, "M5.6 12V14.2H14V8.6H9.6")
        }
        Icon::Paper => {
            line("M2.4 5H9.6V14.2H2.4Z") + &accent(BLUE, "M2.4 2H9.6M2.4 1V3M9.6 1V3M13 5V14.2M12 5H14M12 14.2H14")
        }
        Icon::PrintArea => {
            line("M3 1.8H13V14.2H3Z")
                + &format!(
                    r#"<path d="M5.2 4.4H10.8V10H5.2Z" fill="{BLUE}" fill-opacity="0.45" stroke="{BLUE}"/>"#
                )
        }
        Icon::Breaks => {
            line("M3 5.6V1.8H13V5.6M3 10.4V14.2H13V10.4") + &accent(BLUE, "M1.4 8H3.8M5.6 8H8M9.8 8H12.2M13.8 8H14.8")
        }
        Icon::PrintTitles => {
            format!(
                r#"<path d="M3 1.8H13V5H3Z" fill="{BLUE}" fill-opacity="0.55" stroke="none"/>"#
            ) + &line("M3 1.8H13V14.2H3ZM3 5H13M3 8H13M3 11H13M8 5V14.2")
        }
        Icon::PagesWide => {
            line("M4 1.8H12V9.4H4Z") + &accent(BLUE, "M2 12.4H14M4 10.8L2 12.4L4 14M12 10.8L14 12.4L12 14")
        }
        Icon::PagesTall => {
            line("M6.4 4H14V12H6.4Z") + &accent(BLUE, "M3.4 2V14M1.8 4L3.4 2L5 4M1.8 12L3.4 14L5 12")
        }
        Icon::PageScale => {
            line("M2.4 5.4H9.4V14H2.4Z") + &accent(BLUE, "M6 2H13.6V11.4M8.4 7.4L13.4 2.2M10.4 2H13.6V5.2")
        }
        Icon::Print => {
            line("M4.4 5.6V1.8H11.6V5.6M4.4 11.4H2V5.6H14V11.4H11.6")
                + &accent(BLUE, "M4.4 9.2H11.6V14.2H4.4Z")
        }
        Icon::Pdf => {
            line("M3 1.8H9.4L13 5.4V14.2H3ZM9.2 2V5.6H12.8")
                + &accent(RED, "M5 12C7 11 8.4 8.6 8 7C7.4 6.6 7 8 8.4 10C9.4 11.2 11 11.4 11.2 10.8C11 10 7.4 10.6 5 12")
        }
        Icon::New => {
            line("M3 1.8H9.4L13 5.4V14.2H3ZM9.2 2V5.6H12.8") + &accent(GREEN, "M8 7.4V12M5.7 9.7H10.3")
        }
        Icon::Open => {
            accent(ORANGE, "M1.8 13V3.2H6L7.4 5H12.6V7") + &accent(ORANGE, "M1.8 13L4 7H14.6L12.6 13Z")
        }
        Icon::SaveAs => {
            line("M2.5 2.5H10.2L12.5 4.8V6M6.4 13.5H2.5V2.5M4.8 2.8V6H9V2.8")
                + &accent(BLUE, "M8 14.2L8.6 11.8L13 7.4L14.8 9.2L10.4 13.6Z")
        }
        Icon::Exit => line("M3 3L13 13M13 3L3 13"),
        Icon::Back => line("M13.4 8H2.8M7 3.6L2.6 8L7 12.4"),
        Icon::More => {
            [3.0, 8.0, 13.0]
                .map(|x| {
                    format!(r#"<circle cx="{x}" cy="8" r="1.1" fill="currentColor" stroke="none"/>"#)
                })
                .concat()
        }
        Icon::Collapse => line("M4 10L8 6L12 10"),
        Icon::Expand => line("M4 6L8 10L12 6"),
    };
    svg(&body)
}

/// A magnifying glass, with `d` in it.
fn lens(d: &str) -> String {
    r#"<circle cx="6.6" cy="6.6" r="4.6"/>"#.to_owned()
        + &format!(r#"<path d="M10.1 10.1L14 14" stroke="{BLUE}" stroke-width="2"/>"#)
        + &accent(BLUE, d)
}

/// A book with a drawing on its cover (the function categories).
fn book(d: &str) -> String {
    line("M3 12.6V3.4A1.6 1.6 0 0 1 4.6 1.8H13V11.2H4.4A1.4 1.4 0 0 0 4.4 14.2H13V11.2")
        + &accent(BLUE, &{
            // The drawings are made for a cover in the middle.
            d.to_owned()
        })
}

/// ".0 → .00" (`more`) and ".00 → .0".
fn decimals(more: bool) -> String {
    let zero = |x: f32, y: f32| {
        format!(r#"<rect x="{x}" y="{y}" width="3.2" height="5" rx="1.6" stroke-width="1.1"/>"#)
    };
    let dot = |x: f32, y: f32| {
        format!(r#"<circle cx="{x}" cy="{y}" r="0.8" fill="currentColor" stroke="none"/>"#)
    };
    let (arrow_y, one_y, two_y) = if more {
        (4.0, 1.6, 9.2)
    } else {
        (11.8, 9.2, 1.6)
    };
    let one = dot(2.0, one_y + 4.8) + &zero(3.6, one_y);
    let two = dot(5.4, two_y + 4.8) + &zero(7.0, two_y) + &zero(11.4, two_y);
    let arrow = if more {
        format!(
            "M14.2 {arrow_y}H9.2M11 {}L9.2 {arrow_y}L11 {}",
            arrow_y - 1.8,
            arrow_y + 1.8
        )
    } else {
        format!(
            "M9.2 {arrow_y}H14.2M12.4 {}L14.2 {arrow_y}L12.4 {}",
            arrow_y - 1.8,
            arrow_y + 1.8
        )
    };
    one + &two + &accent(BLUE, &arrow)
}
