//! The Format Cells window (Ctrl+1), and the small Insert and Delete
//! windows that ask which way cells shift. What they hold is
//! [`crate::format_cells`] and [`crate::shortcuts`].

use nsh_base::theme;
use nsh_core::element::desktop::MenuItem;
use nsh_core::prelude::*;
use sg_calc::Axis;
use sg_calc::style::{Edge, FormatChange, LineStyle, Underline, VertAlign};

use crate::dialogs::{button, check, choice, field, page_tabs, radio, window};
use crate::editing::Input;
use crate::format_cells::{
    ACROSS, Category, DOWN, FormatDraft, FormatPage, LINES, Negative, SYMBOLS, Side, flip_script,
};
use crate::grid::{Grid, open_selected};
use crate::ribbon::spec::FONTS;
use crate::ribbon::view::hover;
use crate::rule_windows::color_choice;
use crate::shortcuts::CellsChoice;

type Draft = Signal<FormatDraft>;

fn label(t: &'static str) -> impl IntoElement {
    text(t).text_sm().whitespace_nowrap()
}

fn row(name: &'static str) -> View {
    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(view().w(px(110.0)).child(label(name)))
}

/// A menu of named values, the one in use shown.
fn named<T: PartialEq + Copy + 'static>(
    grid: Grid,
    width: f32,
    list: &'static [(T, &'static str)],
    now: impl Fn() -> T + Copy + 'static,
    pick: impl Fn(T) + Copy + 'static,
) -> View {
    let shown = move || {
        let now = now();
        let name = list.iter().find(|(v, _)| *v == now).map_or("", |(_, n)| n);
        SharedString::from(name)
    };
    choice(grid, width, shown, move || {
        let now = now();
        list.iter()
            .map(|&(value, name)| {
                MenuItem::new(name)
                    .checked(value == now)
                    .on_select(move || pick(value))
            })
            .collect()
    })
}

/// A text box on one of the draft's texts.
fn typed(
    draft: Draft,
    width: f32,
    get: fn(&FormatDraft) -> &String,
    set: fn(&mut FormatDraft, &str),
) -> nsh_core::element::Input {
    field(width)
        .value(move || draft.with(|d| get(d).clone()))
        .on_change(move |t: &str| draft.update(|d| set(d, t)))
}

pub fn format_window(grid: Grid, start: FormatDraft) -> impl IntoElement {
    let page = signal(start.page);
    let draft = signal(start);
    let first = stored(true);
    let ok = move || match draft.with_untracked(|d| d.apply()) {
        Ok(action) => grid.close_dialog_then(Input::Format(action)),
        Err(why) => grid.update(|m| m.refuse(&why)),
    };
    let shown = dynamic(move || {
        let opening = first.replace(false);
        vec![match page.get() {
            FormatPage::Number => number_page(grid, draft).into_element(),
            FormatPage::Alignment => alignment_page(grid, draft).into_element(),
            FormatPage::Font => font_page(grid, draft, opening).into_element(),
            FormatPage::Border => border_page(grid, draft).into_element(),
            FormatPage::Fill => fill_page(grid, draft).into_element(),
        }]
    });
    let opens_in_a_box = draft.with_untracked(|d| d.page == FormatPage::Font);
    let body = view()
        .flex_col()
        .gap_3()
        .child(page_tabs(page, &FormatPage::ALL))
        .child(view().flex_col().min_h(px(300.0)).child(shown));
    window(grid, "Format Cells", 540.0, !opens_in_a_box, ok, body)
}

fn number_page(grid: Grid, draft: Draft) -> View {
    let mut categories = view().flex_col();
    for (category, name) in Category::ALL {
        let on = move || draft.with(|d| d.number.category == category);
        categories = categories.child(line_to_pick(name, on, move || {
            draft.update(|d| d.pick_category(category));
        }));
    }
    let category = computed(move || draft.with(|d| d.number.category));
    let options = dynamic(move || number_options(grid, draft, category.get()));
    view()
        .flex_row()
        .gap_3()
        .child(
            scroll()
                .w(px(130.0))
                .h(px(290.0))
                .border(px(1.0))
                .border_color(move || theme().border)
                .child(categories),
        )
        .child(
            view()
                .flex_1()
                .flex_col()
                .gap_2()
                .child(text("Sample").text_xs())
                .child(
                    view()
                        .h(px(30.0))
                        .px_2()
                        .justify_center()
                        .overflow_hidden()
                        .border(px(1.0))
                        .border_color(move || theme().border)
                        .child(
                            text(move || SharedString::from(draft.with(|d| d.sample())))
                                .text_sm()
                                .whitespace_nowrap(),
                        ),
                )
                .child(view().flex_col().gap_2().child(options)),
        )
}

/// A line of a list that is picked by a click.
fn line_to_pick(
    name: &'static str,
    on: impl Fn() -> bool + 'static,
    pick: impl Fn() + 'static,
) -> View {
    view()
        .px_2()
        .h(px(24.0))
        .justify_center()
        .bg(move || {
            if on() {
                theme().accent
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .hover(|s| s.bg(hover()))
        .label(name)
        .on_press(pick)
        .child(text(name).text_sm().whitespace_nowrap())
}

fn number_options(grid: Grid, draft: Draft, category: Category) -> Vec<AnyElement> {
    let mut rows: Vec<AnyElement> = Vec::new();
    if category.has_decimals() {
        let decimals = typed(draft, 60.0, |d| &d.decimals, FormatDraft::type_decimals);
        rows.push(row("Decimal places:").child(decimals).into_element());
    }
    match category {
        Category::Number => rows.push(
            check(
                "Use 1000 Separator (,)",
                move || draft.with(|d| d.number.thousands),
                move || {
                    draft.update(|d| {
                        d.number.thousands = !d.number.thousands;
                        d.numbers_changed();
                    });
                },
            )
            .into_element(),
        ),
        Category::Currency | Category::Accounting => {
            let shown = move || SharedString::from(SYMBOLS[draft.with(|d| d.number.symbol)]);
            let items = move || {
                let now = draft.with_untracked(|d| d.number.symbol);
                SYMBOLS
                    .into_iter()
                    .enumerate()
                    .map(|(i, name)| {
                        MenuItem::new(name).checked(i == now).on_select(move || {
                            draft.update(|d| {
                                d.number.symbol = i;
                                d.numbers_changed();
                            });
                        })
                    })
                    .collect()
            };
            rows.push(
                row("Symbol:")
                    .child(choice(grid, 110.0, shown, items))
                    .into_element(),
            );
        }
        _ => {}
    }
    if matches!(category, Category::Number | Category::Currency) {
        let pick = move |n: Negative| {
            draft.update(|d| {
                d.number.negative = n;
                d.numbers_changed();
            });
        };
        let now = move || draft.with(|d| d.number.negative);
        rows.push(
            row("Negative numbers:")
                .child(named(grid, 180.0, &Negative::ALL, now, pick))
                .into_element(),
        );
    }
    if category == Category::Custom {
        let code = typed(draft, 330.0, |d| &d.code, FormatDraft::set_code);
        rows.push(label("Type:").into_element());
        rows.push(code.into_element());
    }
    if !category.types().is_empty() {
        let mut types = view().flex_col();
        for &code in category.types() {
            let on = move || draft.with(|d| d.code == code);
            types = types.child(line_to_pick(code, on, move || {
                draft.update(|d| d.set_code(code));
            }));
        }
        rows.push(
            scroll()
                .h(px(160.0))
                .border(px(1.0))
                .border_color(move || theme().border)
                .child(types)
                .into_element(),
        );
    }
    let note = match category {
        Category::General => "General format cells have no specific number format.",
        Category::Text => {
            "Text format cells are treated as text even when a number is in the cell."
        }
        Category::Accounting => "Accounting formats line up the currency symbols and decimals.",
        _ => "",
    };
    if !note.is_empty() {
        rows.push(
            text(note)
                .text_xs()
                .text_color(move || theme().muted_foreground)
                .into_element(),
        );
    }
    rows
}

fn alignment_page(grid: Grid, draft: Draft) -> View {
    let set = move |change: FormatChange| draft.update(|d| d.set(change));
    view()
        .flex_col()
        .gap_2()
        .child(row("Horizontal:").child(named(
            grid,
            200.0,
            &ACROSS,
            move || draft.with(|d| d.look().alignment.horizontal),
            move |h| set(FormatChange::HAlign(h)),
        )))
        .child(row("Vertical:").child(named(
            grid,
            200.0,
            &DOWN,
            move || draft.with(|d| d.look().alignment.vertical),
            move |v| set(FormatChange::VAlign(v)),
        )))
        .child(row("Indent:").child(typed(
            draft,
            60.0,
            |d| &d.indent,
            |d, t| t.clone_into(&mut d.indent),
        )))
        .child(
            row("Orientation:")
                .child(typed(
                    draft,
                    60.0,
                    |d| &d.degrees,
                    |d, t| t.clone_into(&mut d.degrees),
                ))
                .child(label("degrees (-90 to 90)")),
        )
        .child(check(
            "Wrap text",
            move || draft.with(|d| d.look().alignment.wrap),
            move || {
                let on = draft.with_untracked(|d| d.look().alignment.wrap);
                set(FormatChange::Wrap(!on));
            },
        ))
        .child(check(
            "Shrink to fit",
            move || draft.with(|d| d.look().alignment.shrink),
            move || {
                let on = draft.with_untracked(|d| d.look().alignment.shrink);
                set(FormatChange::Shrink(!on));
            },
        ))
}

const UNDERLINES: [(Underline, &str); 5] = [
    (Underline::None, "None"),
    (Underline::Single, "Single"),
    (Underline::Double, "Double"),
    (Underline::SingleAccounting, "Single Accounting"),
    (Underline::DoubleAccounting, "Double Accounting"),
];

fn font_page(grid: Grid, draft: Draft, opening: bool) -> View {
    let set = move |change: FormatChange| draft.update(|d| d.set(change));
    let name_now = move |d: &FormatDraft| d.look().font.name;
    let start = draft.with_untracked(name_now);
    let name = field(190.0)
        .value(move || draft.with(name_now))
        .on_change(move |t: &str| {
            if draft.with_untracked(name_now) != t {
                set(FormatChange::FontName(t.to_owned()));
            }
        });
    let fonts = move || {
        FONTS
            .iter()
            .map(|&name| {
                MenuItem::new(name).on_select(move || set(FormatChange::FontName(name.to_owned())))
            })
            .collect()
    };
    let sizes = move || {
        crate::actions::SIZES
            .iter()
            .map(|size| {
                let size = size.to_string();
                MenuItem::new(size.clone())
                    .on_select(move || draft.update(|d| d.size.clone_from(&size)))
            })
            .collect()
    };
    let flip = move |name: &'static str,
                     get: fn(&FormatDraft) -> bool,
                     change: fn(bool) -> FormatChange| {
        check(
            name,
            move || draft.with(get),
            move || set(change(!draft.with_untracked(get))),
        )
    };
    let script = move |name: &'static str, what: VertAlign| {
        check(
            name,
            move || draft.with(|d| d.look().font.vert_align == what),
            move || {
                let now = draft.with_untracked(|d| d.look().font.vert_align);
                set(flip_script(now, what));
            },
        )
    };
    view()
        .flex_col()
        .gap_2()
        .child(
            row("Font:")
                .child(if opening {
                    open_selected(name, &start)
                } else {
                    name
                })
                .child(choice(grid, 110.0, SharedString::from("Fonts"), fonts)),
        )
        .child(
            row("Size:")
                .child(typed(
                    draft,
                    60.0,
                    |d| &d.size,
                    |d, t| t.clone_into(&mut d.size),
                ))
                .child(choice(grid, 80.0, SharedString::from("Sizes"), sizes)),
        )
        .child(
            row("Style:")
                .child(flip("Bold", |d| d.look().font.bold, FormatChange::Bold))
                .child(flip(
                    "Italic",
                    |d| d.look().font.italic,
                    FormatChange::Italic,
                )),
        )
        .child(row("Underline:").child(named(
            grid,
            180.0,
            &UNDERLINES,
            move || draft.with(|d| d.look().font.underline),
            move |u| set(FormatChange::Underline(u)),
        )))
        .child(row("Color:").child(color_choice(
            grid,
            Some("Automatic"),
            move || draft.with(FormatDraft::font_color),
            move |c| {
                set(FormatChange::FontColor(
                    c.unwrap_or(sg_calc::style::Color::Auto),
                ));
            },
        )))
        .child(
            row("Effects:")
                .child(flip(
                    "Strikethrough",
                    |d| d.look().font.strike,
                    FormatChange::Strike,
                ))
                .child(script("Superscript", VertAlign::Superscript))
                .child(script("Subscript", VertAlign::Subscript)),
        )
}

/// How thick a line of the preview is.
fn thickness(edge: Option<Edge>) -> f32 {
    match edge.map(|e| e.style) {
        None | Some(LineStyle::None) => 0.0,
        Some(LineStyle::Thick | LineStyle::Double) => 3.0,
        Some(
            LineStyle::Medium
            | LineStyle::MediumDashed
            | LineStyle::MediumDashDot
            | LineStyle::MediumDashDotDot
            | LineStyle::SlantDashDot,
        ) => 2.0,
        Some(_) => 1.0,
    }
}

fn border_page(grid: Grid, draft: Draft) -> View {
    let preset = move |name: &'static str, sides: &'static [(Side, bool)]| {
        button(name, move || {
            draft.update(|d| {
                for &(side, on) in sides {
                    d.set_side(side, on);
                }
            });
        })
    };
    const NONE: [(Side, bool); 6] = [
        (Side::Top, false),
        (Side::Horizontal, false),
        (Side::Bottom, false),
        (Side::Left, false),
        (Side::Vertical, false),
        (Side::Right, false),
    ];
    const OUTLINE: [(Side, bool); 4] = [
        (Side::Top, true),
        (Side::Bottom, true),
        (Side::Left, true),
        (Side::Right, true),
    ];
    const INSIDE: [(Side, bool); 2] = [(Side::Horizontal, true), (Side::Vertical, true)];
    let mut sides = view().flex_col().gap_2();
    for (side, name) in Side::ALL {
        sides = sides.child(check(
            name,
            move || draft.with(|d| d.edge(side).is_some()),
            move || draft.update(|d| d.flip_side(side)),
        ));
    }
    view()
        .flex_col()
        .gap_3()
        .child(
            row("Line:")
                .child(named(
                    grid,
                    180.0,
                    &LINES,
                    move || draft.with(|d| d.line),
                    move |line| draft.update(|d| d.line = line),
                ))
                .child(color_choice(
                    grid,
                    Some("Automatic"),
                    move || draft.with(|d| d.line_color),
                    move |c| draft.update(|d| d.line_color = c),
                )),
        )
        .child(
            row("Presets:")
                .child(preset("None", &NONE))
                .child(preset("Outline", &OUTLINE))
                .child(preset("Inside", &INSIDE)),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap_4()
                .child(sides)
                .child(border_preview(grid, draft)),
        )
        .child(
            text("Pick a line, then the sides it goes on.")
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
}

/// Two rows of two cells with the lines chosen.
fn border_preview(grid: Grid, draft: Draft) -> View {
    const WIDTH: f32 = 180.0;
    const HEIGHT: f32 = 100.0;
    let line = move |side: Side| {
        let edge = move || draft.with(|d| d.edge(side));
        let across = matches!(side, Side::Top | Side::Horizontal | Side::Bottom);
        let at = match side {
            Side::Top | Side::Left => 0.0,
            Side::Horizontal | Side::Vertical => 0.5,
            Side::Bottom | Side::Right => 1.0,
        };
        let shown = view().absolute().bg(move || {
            let rgb = edge()
                .and_then(|e| e.color)
                .and_then(|c| grid.model.with(|m| m.shown_color(c)));
            rgb.map_or(theme().foreground, |c| AdaptiveColor::rgb(c, c))
        });
        // Around the middle of where the side is.
        if across {
            shown
                .left(px(20.0))
                .w(px(WIDTH))
                .h(move || px(thickness(edge())))
                .top(move || px(16.0 + at * HEIGHT - thickness(edge()) / 2.0))
        } else {
            shown
                .top(px(16.0))
                .h(px(HEIGHT))
                .w(move || px(thickness(edge())))
                .left(move || px(20.0 + at * WIDTH - thickness(edge()) / 2.0))
        }
    };
    let mut preview = view()
        .relative()
        .w(px(WIDTH + 40.0))
        .h(px(HEIGHT + 32.0))
        .border(px(1.0))
        .border_color(move || theme().border);
    for (i, j) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
        preview = preview.child(
            view()
                .absolute()
                .left(px(20.0 + i * WIDTH - 14.0))
                .top(px(16.0 + j * HEIGHT - 9.0))
                .child(text("Text").text_xs()),
        );
    }
    for (side, _) in Side::ALL {
        preview = preview.child(line(side));
    }
    preview
}

fn fill_page(grid: Grid, draft: Draft) -> View {
    let solid = |c: u32| AdaptiveColor::rgb(c, c);
    let now = move || {
        let fill = draft.with(FormatDraft::fill);
        fill.and_then(|c| grid.model.with(|m| m.shown_color(c)))
    };
    view()
        .flex_col()
        .gap_3()
        .child(row("Background color:").child(color_choice(
            grid,
            Some("No Color"),
            move || draft.with(FormatDraft::fill),
            move |c| draft.update(|d| d.set(FormatChange::Fill(c))),
        )))
        .child(text("Sample").text_xs())
        .child(
            view()
                .h(px(60.0))
                .border(px(1.0))
                .border_color(move || theme().border)
                .bg(move || now().map_or(AdaptiveColor::TRANSPARENT, solid)),
        )
}

/// Excel's Insert and Delete windows.
pub fn cells_window(grid: Grid, start: CellsChoice) -> impl IntoElement {
    let picked = signal(start);
    let insert = start.insert;
    let ok = move || grid.close_dialog_then(Input::Lines(picked.get_untracked().action()));
    let names = if insert {
        [
            ("Shift cells right", false, Axis::Cols),
            ("Shift cells down", false, Axis::Rows),
            ("Entire row", true, Axis::Rows),
            ("Entire column", true, Axis::Cols),
        ]
    } else {
        [
            ("Shift cells left", false, Axis::Cols),
            ("Shift cells up", false, Axis::Rows),
            ("Entire row", true, Axis::Rows),
            ("Entire column", true, Axis::Cols),
        ]
    };
    let mut body = view().flex_col().gap_2();
    for (name, lines, axis) in names {
        let this = CellsChoice {
            insert,
            lines,
            axis,
        };
        body = body.child(radio(
            name,
            move || picked.with(|p| *p == this),
            move || picked.set(this),
        ));
    }
    let title = if insert { "Insert" } else { "Delete" };
    window(grid, title, 260.0, true, ok, body)
}
