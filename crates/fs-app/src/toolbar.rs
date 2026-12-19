//! The Home tab's formatting strip: font, alignment, number, styles. The
//! buttons send [`FormatAction`]s to the model through the input queue, so
//! they wait for a running recalculation like typing does.

use fs_calc::style::{Color, FormatChange, HAlign, Underline, VAlign};
use fs_core::format::{BorderPreset, MergeKind, codes};
use nsh_base::theme;
use nsh_core::element::desktop::MenuItem;
use nsh_core::element::input;
use nsh_core::prelude::*;

use crate::editing::Input;
use crate::formatting::FormatAction;
use crate::grid::Grid;

/// The fonts the font menu offers (Windows 11 has them all).
pub const FONTS: [&str; 14] = [
    "Aptos",
    "Arial",
    "Calibri",
    "Calibri Light",
    "Cambria",
    "Candara",
    "Consolas",
    "Courier New",
    "Georgia",
    "Segoe UI",
    "Tahoma",
    "Times New Roman",
    "Trebuchet MS",
    "Verdana",
];

/// Excel's font size list.
pub const SIZES: [f64; 16] = [
    8.0, 9.0, 10.0, 11.0, 12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 24.0, 26.0, 28.0, 36.0, 48.0, 72.0,
];

/// Excel's Standard Colors.
pub const STANDARD_COLORS: [(&str, u32); 10] = [
    ("Dark Red", 0xC0_00_00),
    ("Red", 0xFF_00_00),
    ("Orange", 0xFF_C0_00),
    ("Yellow", 0xFF_FF_00),
    ("Light Green", 0x92_D0_50),
    ("Green", 0x00_B0_50),
    ("Light Blue", 0x00_B0_F0),
    ("Blue", 0x00_70_C0),
    ("Dark Blue", 0x00_20_60),
    ("Purple", 0x70_30_A0),
];

/// The theme's colors, as Excel's color menus name them.
const THEME_COLORS: [(&str, u32); 10] = [
    ("White, Background 1", 0),
    ("Black, Text 1", 1),
    ("Background 2", 2),
    ("Text 2", 3),
    ("Accent 1", 4),
    ("Accent 2", 5),
    ("Accent 3", 6),
    ("Accent 4", 7),
    ("Accent 5", 8),
    ("Accent 6", 9),
];

/// Excel's Orientation menu: name and rotation.
const ORIENTATIONS: [(&str, u32); 6] = [
    ("Angle Counterclockwise", 45),
    ("Angle Clockwise", 135),
    ("Vertical Text", 255),
    ("Rotate Text Up", 90),
    ("Rotate Text Down", 180),
    ("No Rotation", 0),
];

fn send(grid: Grid, action: FormatAction) {
    grid.send(Input::Format(action));
    grid.focus.focus();
}

/// A strip button; `on` shows it pressed.
fn tool(
    label: impl Fn() -> SharedString + 'static,
    on: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> View {
    view()
        .px_2()
        .py_1()
        .rounded(px(4.0))
        .bg(move || {
            if on() {
                theme().accent
            } else {
                theme().background
            }
        })
        .hover(|s| s.bg(theme().accent))
        .on_press(on_press)
        .child(text(label).text_sm())
}

/// A button that opens a menu.
fn menu(
    grid: Grid,
    label: impl Fn() -> SharedString + 'static,
    items: impl Fn() -> Vec<MenuItem> + 'static,
) -> View {
    tool(
        label,
        || false,
        move || {
            grid.show_menu(items());
        },
    )
}

fn fixed(s: &'static str) -> impl Fn() -> SharedString + 'static {
    move || SharedString::from(s)
}

/// A thin line between groups.
fn divider() -> View {
    view().w(px(1.0)).h(px(18.0)).bg(move || theme().border)
}

/// "Automatic"/"No Fill", the theme colors, the standard colors.
fn color_items(grid: Grid, fill: bool) -> Vec<MenuItem> {
    let set = move |color: Option<Color>| {
        let change = if fill {
            FormatChange::Fill(color)
        } else {
            FormatChange::FontColor(color.unwrap_or(Color::Auto))
        };
        send(grid, FormatAction::Set(change));
    };
    let mut items = vec![
        MenuItem::new(if fill { "No Fill" } else { "Automatic" }).on_select(move || set(None)),
        MenuItem::separator(),
    ];
    let theme_items = THEME_COLORS.iter().map(|&(name, index)| {
        MenuItem::new(name).on_select(move || set(Some(Color::Theme { index, tint: 0.0 })))
    });
    items.push(MenuItem::submenu(
        "Theme Colors",
        theme_items.collect::<Vec<_>>(),
    ));
    for &(name, rgb) in &STANDARD_COLORS {
        items
            .push(MenuItem::new(name).on_select(move || set(Some(Color::Argb(0xFF00_0000 | rgb)))));
    }
    items
}

/// The number format prompt (More Number Formats...): a strip under the
/// toolbar with the code in a text box. NSH 0.10.1's alert dialog draws no
/// text field on Windows, so this is ours. Enter applies, Escape cancels.
fn code_prompt(grid: Grid, open: Signal<Option<String>>) -> impl IntoElement {
    let close = move || {
        open.set(None);
        grid.focus.focus();
    };
    let accept = move || {
        let code = open.get_untracked().unwrap_or_default().trim().to_owned();
        open.set(None);
        if code.is_empty() {
            grid.focus.focus();
        } else {
            send(grid, FormatAction::Set(FormatChange::NumberFormat(code)));
        }
    };
    crate::grid::bind("escape", close);
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .border_b(px(1.0))
        .border_color(move || theme().border)
        .child(text("Number format code (as in Excel's Custom category):").text_sm())
        .child(
            input()
                .w(px(360.0))
                .px_1()
                .border(px(1.0))
                .border_color(move || theme().border)
                .text_sm()
                .auto_focus(true)
                .select_text_on_focus(true)
                .auto_correct(false)
                .value(move || open.get().unwrap_or_default())
                .on_change(move |text: &str| open.set(Some(text.to_owned())))
                .on_submit(move |_: &str| accept()),
        )
        .child(tool(fixed("OK"), || false, accept))
        .child(tool(fixed("Cancel"), || false, close))
}
/// The formatting strip.
pub fn format_bar(grid: Grid) -> impl IntoElement {
    let prompt = signal(None::<String>);
    let look = move || grid.read(|m| m.active_look());
    let font_items = move || {
        let current = grid.read(|m| m.active_look().font.name);
        FONTS
            .iter()
            .map(|&name| {
                MenuItem::new(name)
                    .checked(name == current)
                    .on_select(move || {
                        send(
                            grid,
                            FormatAction::Set(FormatChange::FontName(name.to_owned())),
                        )
                    })
            })
            .collect()
    };
    let size_items = move || {
        let current = grid.read(|m| m.active_look().font.size);
        SIZES
            .iter()
            .map(|&size| {
                MenuItem::new(format!("{size}"))
                    .checked((size - current).abs() < 0.01)
                    .on_select(move || send(grid, FormatAction::Set(FormatChange::FontSize(size))))
            })
            .collect()
    };
    let border_items = move || {
        BorderPreset::ALL
            .iter()
            .map(|&(preset, name)| {
                MenuItem::new(name).on_select(move || send(grid, FormatAction::Borders(preset)))
            })
            .collect()
    };
    let merge_items = move || {
        vec![
            MenuItem::new("Merge & Center")
                .on_select(move || send(grid, FormatAction::Merge(MergeKind::Center))),
            MenuItem::new("Merge Across")
                .on_select(move || send(grid, FormatAction::Merge(MergeKind::Across))),
            MenuItem::new("Merge Cells")
                .on_select(move || send(grid, FormatAction::Merge(MergeKind::Cells))),
            MenuItem::new("Unmerge Cells").on_select(move || send(grid, FormatAction::Unmerge)),
        ]
    };
    let orientation_items = move || {
        let current = grid.read(|m| m.active_look().alignment.rotation);
        ORIENTATIONS
            .iter()
            .map(|&(name, r)| {
                MenuItem::new(name)
                    .checked(r == current && r != 0)
                    .on_select(move || send(grid, FormatAction::Set(FormatChange::Rotation(r))))
            })
            .collect()
    };
    let number_items = move || {
        let current = grid.read(|m| m.active_look().number_format_code);
        let mut items: Vec<MenuItem> = codes::MENU
            .iter()
            .map(|&(name, code)| {
                MenuItem::new(name)
                    .checked(code == current)
                    .on_select(move || {
                        send(
                            grid,
                            FormatAction::Set(FormatChange::NumberFormat(code.to_owned())),
                        );
                    })
            })
            .collect();
        items.push(MenuItem::separator());
        items.push(MenuItem::new("More Number Formats...").on_select(move || {
            prompt.set(Some(grid.read(|m| m.active_look().number_format_code)));
        }));
        items
    };
    let style_items = move || {
        let names = grid.read(|m| m.workbook.engine().cell_style_names());
        names
            .into_iter()
            .map(|name| {
                let label = name.clone();
                MenuItem::new(label)
                    .on_select(move || send(grid, FormatAction::Style(name.clone())))
            })
            .collect()
    };
    let format_name = move || {
        let code = grid.read(|m| m.active_look().number_format_code);
        let name = codes::MENU
            .iter()
            .find(|(_, c)| *c == code)
            .map_or("Custom", |(n, _)| n);
        SharedString::from(format!("{name} ▾"))
    };
    let painter = view()
        .px_2()
        .py_1()
        .rounded(px(4.0))
        .bg(move || {
            if grid.read(|m| m.painting()) {
                theme().accent
            } else {
                theme().background
            }
        })
        .hover(|s| s.bg(theme().accent))
        .on_press_down(move |e: &PressEvent| {
            send(
                grid,
                FormatAction::PainterStart {
                    keep: e.clicks >= 2,
                },
            );
        })
        .child(text("Format Painter").text_sm());
    let act = move |a: FormatAction| move || send(grid, a.clone());
    let strip = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .px_2()
        .py_1()
        .gap_1()
        .border_b(px(1.0))
        .border_color(move || theme().border)
        .child(tool(
            fixed("Cut"),
            || false,
            move || {
                grid.send(Input::Copy { cut: true });
                grid.focus.focus();
            },
        ))
        .child(tool(
            fixed("Copy"),
            || false,
            move || {
                grid.send(Input::Copy { cut: false });
                grid.focus.focus();
            },
        ))
        .child(menu(grid, fixed("Paste ▾"), move || grid.paste_items()))
        .child(painter)
        .child(divider())
        .child(menu(
            grid,
            move || SharedString::from(format!("{} ▾", look().font.name)),
            font_items,
        ))
        .child(menu(
            grid,
            move || SharedString::from(format!("{} ▾", look().font.size)),
            size_items,
        ))
        .child(tool(
            fixed("B"),
            move || look().font.bold,
            act(FormatAction::Bold),
        ))
        .child(tool(
            fixed("I"),
            move || look().font.italic,
            act(FormatAction::Italic),
        ))
        .child(tool(
            fixed("U"),
            move || look().font.underline == Underline::Single,
            act(FormatAction::Underline(Underline::Single)),
        ))
        .child(tool(
            fixed("UU"),
            move || look().font.underline == Underline::Double,
            act(FormatAction::Underline(Underline::Double)),
        ))
        .child(tool(
            fixed("S"),
            move || look().font.strike,
            act(FormatAction::Strike),
        ))
        .child(menu(grid, fixed("Borders ▾"), border_items))
        .child(menu(grid, fixed("Fill ▾"), move || {
            color_items(grid, true)
        }))
        .child(menu(grid, fixed("Font Color ▾"), move || {
            color_items(grid, false)
        }))
        .child(divider())
        .child(tool(
            fixed("Top"),
            move || look().alignment.vertical == VAlign::Top,
            act(FormatAction::VAlign(VAlign::Top)),
        ))
        .child(tool(
            fixed("Middle"),
            move || look().alignment.vertical == VAlign::Center,
            act(FormatAction::VAlign(VAlign::Center)),
        ))
        .child(tool(
            fixed("Bottom"),
            move || look().alignment.vertical == VAlign::Bottom,
            act(FormatAction::VAlign(VAlign::Bottom)),
        ))
        .child(tool(
            fixed("Left"),
            move || look().alignment.horizontal == HAlign::Left,
            act(FormatAction::Align(HAlign::Left)),
        ))
        .child(tool(
            fixed("Center"),
            move || look().alignment.horizontal == HAlign::Center,
            act(FormatAction::Align(HAlign::Center)),
        ))
        .child(tool(
            fixed("Right"),
            move || look().alignment.horizontal == HAlign::Right,
            act(FormatAction::Align(HAlign::Right)),
        ))
        .child(menu(grid, fixed("Orientation ▾"), orientation_items))
        .child(tool(
            fixed("Indent −"),
            || false,
            act(FormatAction::Indent(-1)),
        ))
        .child(tool(
            fixed("Indent +"),
            || false,
            act(FormatAction::Indent(1)),
        ))
        .child(tool(
            fixed("Wrap Text"),
            move || look().alignment.wrap,
            act(FormatAction::Wrap),
        ))
        .child(menu(grid, fixed("Merge ▾"), merge_items))
        .child(divider())
        .child(menu(grid, format_name, number_items))
        .child(tool(
            fixed("$"),
            || false,
            act(FormatAction::Set(FormatChange::NumberFormat(
                codes::ACCOUNTING.to_owned(),
            ))),
        ))
        .child(tool(
            fixed("%"),
            || false,
            act(FormatAction::Set(FormatChange::NumberFormat(
                codes::PERCENT.to_owned(),
            ))),
        ))
        .child(tool(
            fixed(","),
            || false,
            act(FormatAction::Set(FormatChange::NumberFormat(
                codes::COMMA.to_owned(),
            ))),
        ))
        .child(tool(
            fixed(".0 +"),
            || false,
            act(FormatAction::Decimals(true)),
        ))
        .child(tool(
            fixed(".00 −"),
            || false,
            act(FormatAction::Decimals(false)),
        ))
        .child(divider())
        .child(menu(grid, fixed("Cell Styles ▾"), style_items))
        .child(tool(
            fixed("Clear Formats"),
            || false,
            act(FormatAction::Set(FormatChange::Clear)),
        ));
    view().flex_col().child(strip).child(when(
        move || prompt.get().is_some(),
        move || code_prompt(grid, prompt),
    ))
}
