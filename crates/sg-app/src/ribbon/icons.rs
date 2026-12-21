//! The app's icons: Microsoft's Fluent UI System Icons (20 × 20, regular;
//! MIT, see `icons/fluent/LICENSE`), and a few of ours in their style
//! (`icons/own`). They are SVG in the text's color, so they follow light
//! and dark, and NSH draws them at device pixels, so they stay sharp at any
//! scale.
use nsh_core::element::ImageSrc;
use sg_core::format::BorderPreset;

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
    Account,
    Update,
    WhatsNew,
    Back,
    More,
    Collapse,
    Expand,
    Previous,
    Next,
    Add,
    Less,
    Accept,
    /// The small marks: of a ticked box, beside what opens a menu under it,
    /// and beside what opens at its right.
    Tick,
    Opens,
    OpensRight,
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

/// The icon's SVG.
pub fn markup(icon: Icon) -> String {
    let drawing = match icon {
        Icon::FontColor => return with_color_bar(icon, None),
        Icon::FillColor => return with_color_bar(icon, Some(0xFF_FF_00)),
        Icon::Borders => return borders(BorderPreset::Bottom),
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
        Icon::Headings => own!("headings"),
        Icon::SortUp => fluent!("text_sort_ascending"),
        Icon::SortDown => fluent!("text_sort_descending"),
        Icon::Sort => fluent!("arrow_sort"),
        Icon::Filter => fluent!("filter"),
        Icon::ClearFilter => fluent!("filter_dismiss"),
        Icon::Reapply => fluent!("filter_sync"),
        Icon::Pictures => fluent!("image"),
        Icon::ColumnChart => fluent!("data_bar_vertical"),
        Icon::LineChart => fluent!("data_line"),
        Icon::PieChart => fluent!("data_pie"),
        Icon::ScatterChart => fluent!("data_scatter"),
        Icon::ChartElement => fluent!("data_bar_vertical_add"),
        Icon::SelectData => fluent!("data_bar_vertical_edit"),
        Icon::Validation => fluent!("table_simple_checkmark"),
        Icon::Function => fluent!("math_formula"),
        Icon::Financial => fluent!("book_coins"),
        Icon::Logical => fluent!("book_question_mark"),
        Icon::TextFunctions => fluent!("book_letter"),
        Icon::DateTime => fluent!("book_clock"),
        Icon::Lookup => fluent!("book_search"),
        Icon::Math => fluent!("book_theta"),
        Icon::MoreFunctions => fluent!("book_toolbox"),
        Icon::Names => fluent!("tag"),
        Icon::Freeze => fluent!("table_freeze_column_and_row"),
        Icon::Gridlines => fluent!("border_all"),
        Icon::Zeros => fluent!("number_circle_0"),
        Icon::Zoom => fluent!("zoom_in"),
        Icon::Zoom100 => fluent!("document_100"),
        Icon::ZoomSelection => fluent!("zoom_fit"),
        Icon::ShowFormulas => fluent!("table_calculator"),
        Icon::PageSetup => fluent!("document_settings"),
        Icon::Margins => fluent!("document_margins"),
        Icon::PageWay => fluent!("orientation"),
        Icon::Paper => fluent!("document_fit"),
        Icon::PrintArea => fluent!("document_print"),
        Icon::Breaks => fluent!("document_page_break"),
        Icon::PrintTitles => fluent!("document_header"),
        Icon::PagesWide => fluent!("auto_fit_width"),
        Icon::PagesTall => fluent!("auto_fit_height"),
        Icon::PageScale => fluent!("document_percent"),
        Icon::Print => fluent!("print"),
        Icon::Pdf => fluent!("document_pdf"),
        Icon::New => fluent!("document_add"),
        Icon::Open => fluent!("folder_open"),
        Icon::SaveAs => fluent!("save_edit"),
        Icon::Exit => fluent!("dismiss"),
        Icon::Account => own!("account"),
        Icon::Update => own!("update"),
        Icon::WhatsNew => own!("sparkle"),
        Icon::Back => fluent!("arrow_left"),
        Icon::Previous => fluent!("chevron_left"),
        Icon::Next => fluent!("chevron_right"),
        Icon::Add => fluent!("add"),
        Icon::Less => fluent!("subtract"),
        Icon::Accept => fluent!("checkmark"),
        Icon::Tick => fluent!("checkmark_small"),
        Icon::Opens => fluent!("chevron_down_small"),
        Icon::OpensRight => fluent!("chevron_right_small"),
    };
    inked(drawing, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every drawing in `icons` belongs to an icon (none is left over), and
    /// is one that takes the text's color.
    #[test]
    fn only_used_drawings_are_kept() {
        let code = include_str!("icons.rs");
        for folder in ["fluent", "own"] {
            let path = format!("{}/icons/{folder}", env!("CARGO_MANIFEST_DIR"));
            let files = std::fs::read_dir(&path).expect("the icons' folder");
            for file in files {
                let file = file.expect("an icon").path();
                if file.extension().is_none_or(|e| e != "svg") {
                    continue;
                }
                let name = file.file_stem().expect("a name").to_string_lossy();
                assert!(
                    code.contains(&format!("!(\"{name}\")")),
                    "{folder}/{name}.svg is not used"
                );
                let drawing = std::fs::read_to_string(&file).expect("an SVG");
                assert!(drawing.starts_with("<svg "), "{name}");
                assert!(!drawing.contains("fill=\""), "{name} has its own color");
                assert!(inked(&drawing, "").contains("currentColor"), "{name}");
            }
        }
    }

    #[test]
    fn the_bar_shows_the_last_color() {
        for icon in [Icon::FillColor, Icon::FontColor] {
            assert!(with_color_bar(icon, Some(0x12_34_56)).contains("#123456"));
        }
        assert!(with_color_bar(Icon::FillColor, None).contains(r#"fill="none""#));
    }
}
