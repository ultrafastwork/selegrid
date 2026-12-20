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

/// The markup of a Fluent icon (`icons/fluent`).
macro_rules! fluent {
    ($name:literal) => {
        include_str!(concat!("../../icons/fluent/", $name, ".svg"))
    };
}

/// The markup of an icon Fluent lacks (`icons/own`), drawn in its style:
/// 20 × 20, lines one pixel wide with round ends.
macro_rules! own {
    ($name:literal) => {
        include_str!(concat!("../../icons/own/", $name, ".svg"))
    };
}

/// A drawing in the text's color, with `under` painted before it.
fn inked(drawing: &str, under: &str) -> String {
    let drawing = drawing.trim_end();
    let colored = drawing.replacen("<svg ", r#"<svg fill="currentColor" "#, 1);
    match colored.find('>') {
        Some(i) if !under.is_empty() => {
            format!("{}{under}{}", &colored[..=i], &colored[i + 1..])
        }
        _ => colored,
    }
}

/// The small ▾ beside a button that opens a menu.
pub fn chevron() -> String {
    inked(fluent!("chevron_down_small"), "")
}

/// Fill Color or Font Color with the last color (0xRRGGBB) in its bar;
/// `None`: an empty bar (no fill) or the text color (automatic).
pub fn with_color_bar(icon: Icon, rgb: Option<u32>) -> String {
    let color = match (rgb, icon) {
        (Some(rgb), _) => format!("#{rgb:06X}"),
        (None, Icon::FontColor) => "currentColor".to_owned(),
        (None, _) => "none".to_owned(),
    };
    match icon {
        Icon::FillColor => {
            let bar = fluent!("color_fill_accent");
            let shape = bar
                .find("<path ")
                .zip(bar.find("</svg>"))
                .map_or("", |(a, b)| &bar[a..b]);
            inked(
                fluent!("color_fill"),
                &format!(r#"<g fill="{color}">{shape}</g>"#),
            )
        }
        _ => inked(
            fluent!("text_color"),
            &format!(
                r#"<path d="M4.5 12.5h11a1 1 0 0 1 1 1v3a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1v-3a1 1 0 0 1 1-1z" fill="{color}"/>"#
            ),
        ),
    }
}

/// The Borders button showing what its main part draws.
pub fn borders(preset: BorderPreset) -> String {
    use BorderPreset as P;
    let drawing = match preset {
        P::None => fluent!("border_none"),
        P::All => fluent!("border_all"),
        P::Outside => fluent!("border_outside"),
        P::ThickOutside => fluent!("border_outside_thick"),
        P::Bottom => fluent!("border_bottom"),
        P::Top => fluent!("border_top"),
        P::Left => fluent!("border_left"),
        P::Right => fluent!("border_right"),
        P::BottomDouble => fluent!("border_bottom_double"),
        P::ThickBottom => fluent!("border_bottom_thick"),
        P::TopAndBottom => fluent!("border_top_bottom"),
        P::TopAndThickBottom => fluent!("border_top_bottom_thick"),
        P::TopAndDoubleBottom => fluent!("border_top_bottom_double"),
    };
    inked(drawing, "")
}

/// The drawing of an icon that has one in `icons`.
fn drawn(icon: Icon) -> Option<&'static str> {
    Some(match icon {
        Icon::Save => fluent!("save"),
        Icon::Undo => fluent!("arrow_undo"),
        Icon::Redo => fluent!("arrow_redo"),
        Icon::Paste => fluent!("clipboard_paste"),
        Icon::Cut => fluent!("cut"),
        Icon::Copy => fluent!("copy"),
        Icon::Painter => fluent!("paint_brush"),
        Icon::GrowFont => fluent!("font_increase"),
        Icon::ShrinkFont => fluent!("font_decrease"),
        Icon::Bold => fluent!("text_bold"),
        Icon::Italic => fluent!("text_italic"),
        Icon::Underline => fluent!("text_underline"),
        Icon::Strike => fluent!("text_strikethrough"),
        Icon::AlignLeft => fluent!("text_align_left"),
        Icon::AlignCenter => fluent!("text_align_center"),
        Icon::AlignRight => fluent!("text_align_right"),
        Icon::Orientation => fluent!("text_direction_rotate_315_right"),
        Icon::IndentLess => fluent!("text_indent_decrease_ltr"),
        Icon::IndentMore => fluent!("text_indent_increase_ltr"),
        Icon::Wrap => fluent!("text_wrap"),
        Icon::Merge => fluent!("table_cells_merge"),
        Icon::Percent => fluent!("text_percent"),
        Icon::Currency => fluent!("money"),
        Icon::Comma => fluent!("comma"),
        Icon::MoreDecimals => fluent!("decimal_arrow_left"),
        Icon::FewerDecimals => fluent!("decimal_arrow_right"),
        Icon::Conditional => fluent!("table_lightning"),
        Icon::Styles => fluent!("table_cell_cross_brush"),
        Icon::InsertCells => fluent!("table_add"),
        Icon::DeleteCells => fluent!("table_dismiss"),
        Icon::FormatCells => fluent!("table_settings"),
        Icon::AutoSum => fluent!("autosum"),
        Icon::FillDown => fluent!("table_move_below"),
        Icon::Clear => fluent!("eraser"),
        Icon::SortFilter => fluent!("arrow_sort_down_lines"),
        Icon::Find => fluent!("search"),
        Icon::More => fluent!("more_horizontal"),
        Icon::Collapse => fluent!("chevron_up"),
        Icon::Expand => fluent!("chevron_down"),
        Icon::AlignTop => own!("align_top"),
        Icon::AlignMiddle => own!("align_middle"),
        Icon::AlignBottom => own!("align_bottom"),
        _ => return None,
    })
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
    if let Some(drawing) = drawn(icon) {
        return inked(drawing, "");
    }
    let body = match icon {
        Icon::FontColor => return with_color_bar(icon, None),
        Icon::FillColor => return with_color_bar(icon, Some(0xFF_FF_00)),
        Icon::Borders => return borders(BorderPreset::Bottom),
        Icon::SortUp => sorted(true),
        Icon::SortDown => sorted(false),
        Icon::Sort => {
            line("M2 2.4H6.2L2 7.2H6.2")
                + &line("M2 14L4.1 9L6.2 14M2.8 12.4H5.4")
                + &accent(BLUE, "M9 4H14.4M9 8H13M9 12H11.4")
        }
        Icon::Filter => accent(ORANGE, "M2 2.6H14L9.6 7.6V12.4L6.4 14V7.6Z"),
        Icon::ClearFilter => {
            line("M1.6 2.6H12L8.2 7V11L5.4 12.4V7Z")
                + &accent(RED, "M10.4 9.8L14.4 13.8M14.4 9.8L10.4 13.8")
        }
        Icon::Validation => {
            line("M2 2.2H11V5.4H2ZM2 7.6H8M2 7.6V10.8H7")
                + &accent(GREEN, "M8.4 11.4L10.6 13.6L14.4 8.6")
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
            solid(
                BLUE,
                "M4.2 9.4H6.2V11.4H4.2ZM7 6H9V8H7ZM11.4 3H13.4V5H11.4Z",
            ),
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
            format!(
                r#"<circle cx="8" cy="8" r="6"/><path d="M8 4.4V8L10.6 9.6" stroke="{BLUE}" stroke-width="1.4"/>"#
            )
        }
        Icon::Lookup => [
            line("M2 2.5H14V8M2 2.5V13.5H7M2 6H14M6 2.5V13.5"),
            format!(r#"<circle cx="10.6" cy="10.4" r="2.3" stroke="{BLUE}"/>"#),
            accent(BLUE, "M12.3 12.1L14.2 14"),
        ]
        .concat(),
        Icon::Math => {
            line("M2 8.8L3.6 8L5.6 13L8.2 3H14")
                + &accent(BLUE, "M8.8 6.6L13.2 11.8M13.2 6.6L8.8 11.8")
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
                + &format!(
                    r#"<ellipse cx="8" cy="8" rx="2" ry="3" stroke="{BLUE}" stroke-width="1.3"/>"#
                )
        }
        Icon::Zoom => lens(""),
        Icon::Zoom100 => {
            line("M3 1.8H9.4L13 5.4V14.2H3ZM9.2 2V5.6H12.8")
                + &accent(
                    BLUE,
                    "M5.2 8.4L6.6 7.4V11.8M8.2 9.6A1.2 2.2 0 0 0 10.6 9.6A1.2 2.2 0 0 0 8.2 9.6",
                )
        }
        Icon::ZoomSelection => lens("M4.6 4.8H8.6V8.4H4.6Z"),
        Icon::ShowFormulas => {
            line("M2 2.5H14V13.5H2ZM2 5.4H14")
                + &accent(
                    BLUE,
                    "M4 8.2H6.4M4 10.4H6.4M8.2 7.6L11.8 11.4M11.8 7.6L8.2 11.4",
                )
        }
        Icon::PageSetup => {
            line("M3 1.8H9.4L13 5.4V14.2H3ZM9.2 2V5.6H12.8")
                + &accent(BLUE, "M5.4 8.2H10.6M5.4 10.2H10.6M5.4 12.2H8.6")
        }
        Icon::Margins => {
            line("M3 1.8H13V14.2H3Z")
                + &accent(BLUE, "M5.4 1.8V14.2M10.6 1.8V14.2M3 4.4H13M3 11.6H13")
        }
        Icon::PageWay => line("M2 1.8H7.4V9.6H2Z") + &accent(BLUE, "M5.6 12V14.2H14V8.6H9.6"),
        Icon::Paper => {
            line("M2.4 5H9.6V14.2H2.4Z")
                + &accent(
                    BLUE,
                    "M2.4 2H9.6M2.4 1V3M9.6 1V3M13 5V14.2M12 5H14M12 14.2H14",
                )
        }
        Icon::PrintArea => {
            line("M3 1.8H13V14.2H3Z")
                + &format!(
                    r#"<path d="M5.2 4.4H10.8V10H5.2Z" fill="{BLUE}" fill-opacity="0.45" stroke="{BLUE}"/>"#
                )
        }
        Icon::Breaks => {
            line("M3 5.6V1.8H13V5.6M3 10.4V14.2H13V10.4")
                + &accent(BLUE, "M1.4 8H3.8M5.6 8H8M9.8 8H12.2M13.8 8H14.8")
        }
        Icon::PrintTitles => {
            format!(r#"<path d="M3 1.8H13V5H3Z" fill="{BLUE}" fill-opacity="0.55" stroke="none"/>"#)
                + &line("M3 1.8H13V14.2H3ZM3 5H13M3 8H13M3 11H13M8 5V14.2")
        }
        Icon::PagesWide => {
            line("M4 1.8H12V9.4H4Z")
                + &accent(BLUE, "M2 12.4H14M4 10.8L2 12.4L4 14M12 10.8L14 12.4L12 14")
        }
        Icon::PagesTall => {
            line("M6.4 4H14V12H6.4Z")
                + &accent(BLUE, "M3.4 2V14M1.8 4L3.4 2L5 4M1.8 12L3.4 14L5 12")
        }
        Icon::PageScale => {
            line("M2.4 5.4H9.4V14H2.4Z")
                + &accent(BLUE, "M6 2H13.6V11.4M8.4 7.4L13.4 2.2M10.4 2H13.6V5.2")
        }
        Icon::Print => {
            line("M4.4 5.6V1.8H11.6V5.6M4.4 11.4H2V5.6H14V11.4H11.6")
                + &accent(BLUE, "M4.4 9.2H11.6V14.2H4.4Z")
        }
        Icon::Pdf => {
            line("M3 1.8H9.4L13 5.4V14.2H3ZM9.2 2V5.6H12.8")
                + &accent(
                    RED,
                    "M5 12C7 11 8.4 8.6 8 7C7.4 6.6 7 8 8.4 10C9.4 11.2 11 11.4 11.2 10.8C11 10 7.4 10.6 5 12",
                )
        }
        Icon::New => {
            line("M3 1.8H9.4L13 5.4V14.2H3ZM9.2 2V5.6H12.8")
                + &accent(GREEN, "M8 7.4V12M5.7 9.7H10.3")
        }
        Icon::Open => {
            accent(ORANGE, "M1.8 13V3.2H6L7.4 5H12.6V7")
                + &accent(ORANGE, "M1.8 13L4 7H14.6L12.6 13Z")
        }
        Icon::SaveAs => {
            line("M2.5 2.5H10.2L12.5 4.8V6M6.4 13.5H2.5V2.5M4.8 2.8V6H9V2.8")
                + &accent(BLUE, "M8 14.2L8.6 11.8L13 7.4L14.8 9.2L10.4 13.6Z")
        }
        Icon::Exit => line("M3 3L13 13M13 3L3 13"),
        Icon::Back => line("M13.4 8H2.8M7 3.6L2.6 8L7 12.4"),
        _ => String::new(),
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
