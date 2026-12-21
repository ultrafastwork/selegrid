//! The list under a filter's button (M8): sorting, the filters by color
//! and by condition (menus beside it), the search box and the values to
//! tick. What it holds and what it asks is [`crate::filters`]' work.

use nsh_base::theme;
use nsh_core::element::desktop::MenuItem;
use nsh_core::element::{input, list};
use nsh_core::prelude::*;
use sg_calc::{Criteria, SortOn};

use crate::data::{ColumnKind, DataAction};
use crate::dialogs::{button, color_name, primary, tick_box};
use crate::editing::Input;
use crate::filters::{FilterAction, FilterChoice, Relation, Row, Tick};
use crate::grid::Grid;
use crate::ribbon::icons::{self, Icon};
use crate::ribbon::view::{glyph, hover, sized, source};

const WIDTH: f32 = 270.0;
const LINE: f32 = 24.0;
/// The height of the list of values.
const LIST: f32 = 220.0;

/// The open list, if any: put over the grid, where its buttons are.
pub fn filter_menu(grid: Grid) -> impl IntoElement {
    dynamic(move || {
        grid.filter_menu
            .get()
            .map(|choice| open_list(grid, choice).into_element())
            .into_iter()
            .collect::<Vec<_>>()
    })
}

fn send(grid: Grid, action: FilterAction) {
    grid.close_filter();
    grid.send(Input::Data(DataAction::Filter(action)));
}

/// Dates a filter can ask for by name: Excel's menu and the file's name.
const PERIODS: [&[(&str, &str)]; 6] = [
    &[
        ("Tomorrow", "tomorrow"),
        ("Today", "today"),
        ("Yesterday", "yesterday"),
    ],
    &[
        ("Next Week", "nextWeek"),
        ("This Week", "thisWeek"),
        ("Last Week", "lastWeek"),
    ],
    &[
        ("Next Month", "nextMonth"),
        ("This Month", "thisMonth"),
        ("Last Month", "lastMonth"),
    ],
    &[
        ("Next Quarter", "nextQuarter"),
        ("This Quarter", "thisQuarter"),
        ("Last Quarter", "lastQuarter"),
    ],
    &[
        ("Next Year", "nextYear"),
        ("This Year", "thisYear"),
        ("Last Year", "lastYear"),
    ],
    &[("Year to Date", "yearToDate")],
];

const ALL_IN_PERIOD: [(&str, &str); 16] = [
    ("Quarter 1", "Q1"),
    ("Quarter 2", "Q2"),
    ("Quarter 3", "Q3"),
    ("Quarter 4", "Q4"),
    ("January", "M1"),
    ("February", "M2"),
    ("March", "M3"),
    ("April", "M4"),
    ("May", "M5"),
    ("June", "M6"),
    ("July", "M7"),
    ("August", "M8"),
    ("September", "M9"),
    ("October", "M10"),
    ("November", "M11"),
    ("December", "M12"),
];

/// The Text, Number or Date Filters menu.
fn conditions(grid: Grid, choice: &FilterChoice) -> Vec<MenuItem> {
    let col = choice.list.col;
    let now = choice.criteria.clone();
    let relation = move |label: &'static str, relation: Relation| {
        MenuItem::new(label).on_select(move || send(grid, FilterAction::Custom { col, relation }))
    };
    let dynamic = move |label: &'static str, kind: &'static str| {
        let criteria = Criteria::Dynamic(kind.to_owned());
        MenuItem::new(label)
            .checked(now.as_ref() == Some(&criteria))
            .on_select(move || send(grid, FilterAction::Set(col, Some(criteria.clone()))))
    };
    let custom = relation("Custom Filter...", Relation::Equals);
    match choice.kind {
        ColumnKind::Text => vec![
            relation("Equals...", Relation::Equals),
            relation("Does Not Equal...", Relation::DoesNotEqual),
            MenuItem::separator(),
            relation("Begins With...", Relation::BeginsWith),
            relation("Ends With...", Relation::EndsWith),
            MenuItem::separator(),
            relation("Contains...", Relation::Contains),
            relation("Does Not Contain...", Relation::DoesNotContain),
            MenuItem::separator(),
            custom,
        ],
        ColumnKind::Number => vec![
            relation("Equals...", Relation::Equals),
            relation("Does Not Equal...", Relation::DoesNotEqual),
            MenuItem::separator(),
            relation("Greater Than...", Relation::Greater),
            relation("Greater Than Or Equal To...", Relation::GreaterOrEqual),
            relation("Less Than...", Relation::Less),
            relation("Less Than Or Equal To...", Relation::LessOrEqual),
            MenuItem::new("Between...").on_select(move || send(grid, FilterAction::Between(col))),
            MenuItem::separator(),
            MenuItem::new("Top 10...").on_select(move || send(grid, FilterAction::Top(col))),
            dynamic("Above Average", "aboveAverage"),
            dynamic("Below Average", "belowAverage"),
            MenuItem::separator(),
            custom,
        ],
        ColumnKind::Date => {
            let mut items = vec![
                relation("Equals...", Relation::Equals),
                MenuItem::separator(),
                relation("Before...", Relation::Less),
                relation("After...", Relation::Greater),
                MenuItem::new("Between...")
                    .on_select(move || send(grid, FilterAction::Between(col))),
                MenuItem::separator(),
            ];
            for group in PERIODS {
                items.extend(group.iter().map(|(label, kind)| dynamic(label, kind)));
                items.push(MenuItem::separator());
            }
            items.push(MenuItem::submenu(
                "All Dates in the Period",
                ALL_IN_PERIOD
                    .iter()
                    .map(|(label, kind)| dynamic(label, kind))
                    .collect::<Vec<_>>(),
            ));
            items.push(custom);
            items
        }
    }
}

/// The colors of the column as menu items; `pick` gets a fill (`false`) or
/// a font (`true`) color.
fn colors(
    choice: &FilterChoice,
    pick: impl Fn(bool, Option<u32>) + Copy + 'static,
) -> Vec<MenuItem> {
    let mut items = Vec::new();
    for (font, title, colors) in [
        (false, "By Cell Color", &choice.list.fills),
        (true, "By Font Color", &choice.list.fonts),
    ] {
        if colors.len() < 2 {
            continue;
        }
        if !items.is_empty() {
            items.push(MenuItem::separator());
        }
        items.push(MenuItem::new(title).disabled(true));
        for &color in colors {
            let item = MenuItem::new(color_name(color, font)).on_select(move || pick(font, color));
            items.push(match color {
                Some(rgb) => item.icon(icons::swatch(rgb)),
                None => item,
            });
        }
    }
    items
}

/// A command of the list: `menu` shows the mark of one that opens a menu.
fn line(label: String, enabled: bool, checked: bool, menu: bool) -> View {
    view()
        .flex_row()
        .items_center()
        .h(px(LINE))
        .px_2()
        .gap_1()
        .rounded(px(4.0))
        .opacity(if enabled { 1.0_f32 } else { 0.4 })
        .hover(move |s| if enabled { s.bg(hover()) } else { s })
        .label(label.clone())
        .child(
            view()
                .w(px(16.0))
                .opacity(if checked { 1.0_f32 } else { 0.0 })
                .child(glyph(Icon::Tick, 12.0)),
        )
        .child(
            view()
                .flex_1()
                .overflow_hidden()
                .child(text(label).text_sm().whitespace_nowrap()),
        )
        .child(
            view()
                .opacity(if menu { 1.0_f32 } else { 0.0 })
                .child(glyph(Icon::OpensRight, 10.0)),
        )
}

/// A line that opens a menu of `items` at its right.
fn menu_line(
    grid: Grid,
    label: &str,
    enabled: bool,
    checked: bool,
    items: impl Fn() -> Vec<MenuItem> + 'static,
) -> View {
    let at = element_ref();
    line(label.to_owned(), enabled, checked, true)
        .element_ref(&at)
        .on_press(move |e: &PressEvent| {
            if enabled {
                grid.show_menu_by(&at, e, (WIDTH - 20.0, 0.0), items());
            }
        })
}

fn rule() -> View {
    view().h(px(1.0)).my(px(3.0)).bg(move || theme().border)
}

fn open_list(grid: Grid, start: FilterChoice) -> impl IntoElement {
    let col = start.list.col;
    let at = grid.model.with(|m| {
        let button = m.filter_button_at(col)?;
        Some(crate::view::on_screen(&button, m.zoom()))
    });
    let (x, y, w, h) = at.map_or((0.0, 0.0, 1.0, 1.0), |r| (r.x, r.y, r.w, r.h));
    let anchor = element_ref();
    let rows = signal(start.rows());
    let header = start.header.clone();
    let kind = start.kind;
    let criteria = start.criteria.clone();
    let has_colors = start.list.fills.len() > 1 || start.list.fonts.len() > 1;
    let choice = signal(start);
    let change = move |f: &dyn Fn(&mut FilterChoice)| {
        choice.update(|c| f(c));
        let new = choice.with_untracked(|c| c.rows());
        if rows.with_untracked(|r| *r != new) {
            rows.set(new);
        }
    };
    let ok = move || {
        let (can, criteria) = choice.with_untracked(|c| (c.can_apply(), c.chosen_criteria()));
        if can {
            send(grid, FilterAction::Set(col, criteria));
        }
    };
    crate::grid::bind_ok(grid, ok);
    let orders = kind.orders();
    let sort = move |descending: bool| {
        line(
            format!("Sort {}", orders[usize::from(descending)]),
            true,
            false,
            false,
        )
        .on_press(move || {
            send(
                grid,
                FilterAction::Sort {
                    col,
                    descending,
                    on: SortOn::Values,
                },
            );
        })
    };
    let sort_colors = move || {
        choice.with_untracked(|c| {
            colors(c, move |font, color| {
                let on = if font {
                    SortOn::FontColor(color)
                } else {
                    SortOn::Fill(color)
                };
                send(
                    grid,
                    FilterAction::Sort {
                        col,
                        descending: false,
                        on,
                    },
                );
            })
        })
    };
    let filter_colors = move || {
        choice.with_untracked(|c| {
            colors(c, move |font, color| {
                send(grid, FilterAction::Color { col, font, color });
            })
        })
    };
    let conditions_name = match kind {
        ColumnKind::Text => "Text Filters",
        ColumnKind::Number => "Number Filters",
        ColumnKind::Date => "Date Filters",
    };
    let by_color = matches!(criteria, Some(Criteria::Color { .. }));
    let by_condition = matches!(
        criteria,
        Some(Criteria::Custom { .. } | Criteria::Top { .. } | Criteria::Dynamic(_))
    );
    let filtering = criteria.is_some();

    let values = list(
        move || rows.with(Vec::len),
        move |place| {
            let row = move || rows.with(|r| r.get(place.index()).copied());
            value_line(choice, row, change)
        },
    )
    .estimated_item_size(px(LINE))
    .h(px(LIST));

    let body = view()
        .flex_col()
        .w(px(WIDTH))
        .p_1()
        .rounded(px(8.0))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().popover)
        .text_color(move || theme().popover_foreground)
        .shadow_md()
        .child(sort(false))
        .child(sort(true))
        .child(menu_line(
            grid,
            "Sort by Color",
            has_colors,
            false,
            sort_colors,
        ))
        .child(rule())
        .child(
            line(
                format!("Clear Filter From \"{header}\""),
                filtering,
                false,
                false,
            )
            .on_press(move || {
                if filtering {
                    send(grid, FilterAction::Set(col, None));
                }
            }),
        )
        .child(menu_line(
            grid,
            "Filter by Color",
            has_colors,
            by_color,
            filter_colors,
        ))
        .child(menu_line(
            grid,
            conditions_name,
            true,
            by_condition,
            move || choice.with_untracked(|c| conditions(grid, c)),
        ))
        .child(rule())
        .child(
            view().px_1().pb_1().child(
                input()
                    .h(px(24.0))
                    .px_1()
                    .border(px(1.0))
                    .border_color(move || theme().border)
                    .text_sm()
                    .placeholder("Search")
                    .auto_focus(true)
                    .auto_correct(false)
                    .on_change(move |t: &str| change(&|c| c.set_search(t))),
            ),
        )
        .child(
            view()
                .mx_1()
                .border(px(1.0))
                .border_color(move || theme().border)
                .child(values)
                .child(when(
                    move || rows.with(Vec::is_empty),
                    || view().absolute().p_2().child(text("No matches").text_sm()),
                )),
        )
        .child(
            view()
                .flex_row()
                .justify_end()
                .gap_2()
                .p_1()
                .child(primary("OK", ok).opacity(move || {
                    if choice.with(FilterChoice::can_apply) {
                        1.0_f32
                    } else {
                        0.4
                    }
                }))
                .child(button("Cancel", move || grid.close_filter())),
        );

    view()
        .absolute()
        .left(px(x as f32))
        .top(px(y as f32))
        .w(px(w as f32))
        .h(px(h as f32))
        .element_ref(&anchor)
        .child(
            overlay()
                .anchor(&anchor)
                .placement(Placement::Bottom)
                .align(Align::Start)
                .on_press_outside(move |_: &Point<Points>| {
                    if !grid.menu_took_key() {
                        grid.close_filter();
                    }
                })
                .on_cancel(move || {
                    if !grid.menu_took_key() {
                        grid.close_filter();
                    }
                })
                .child(body),
        )
}

/// A value's line: its box, and for years and months the mark that opens
/// them.
fn value_line(
    choice: Signal<FilterChoice>,
    row: impl Fn() -> Option<Row> + Copy + 'static,
    change: impl Fn(&dyn Fn(&mut FilterChoice)) + Copy + 'static,
) -> impl IntoElement {
    let indent = move || match row() {
        Some(Row::Month(..)) => 16.0,
        Some(Row::Item(i))
            if choice
                .with(|c| !c.searching() && c.item(i).is_some_and(|item| item.date.is_some())) =>
        {
            32.0
        }
        _ => 0.0,
    };
    let mark = move || {
        let opened = row().and_then(|r| choice.with(|c| c.opened(r)));
        source(if opened == Some(true) {
            Icon::Opens
        } else {
            Icon::OpensRight
        })
    };
    let opens = move || row().is_some_and(|r| choice.with(|c| c.opened(r)).is_some());
    let tick = move || row().map_or(Tick::Off, |r| choice.with(|c| c.tick(r)));
    let label = move || {
        let label = row().map_or_else(String::new, |r| choice.with(|c| row_label(c, r)));
        SharedString::from(label)
    };
    view()
        .flex_row()
        .items_center()
        .h(px(LINE))
        .px_1()
        .gap_1()
        .pl(move || px(4.0 + indent()))
        .hover(|s| s.bg(hover()))
        .on_press(move || {
            if let Some(r) = row() {
                change(&|c| c.flip(r));
            }
        })
        .child(
            view()
                .w(px(14.0))
                .h(px(LINE))
                .items_center()
                .justify_center()
                .on_press(move || {
                    if let Some(r) = row() {
                        change(&|c| c.toggle_open(r));
                    }
                })
                .opacity(move || if opens() { 1.0_f32 } else { 0.0 })
                .child(sized(mark, 10.0)),
        )
        .child(
            view()
                .relative()
                .child(tick_box(15.0, move || tick() == Tick::On))
                // Some of what is under it: a smaller box in the box.
                .child(
                    view()
                        .absolute()
                        .left(px(4.0))
                        .top(px(4.0))
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded(px(1.0))
                        .opacity(move || if tick() == Tick::Part { 1.0_f32 } else { 0.0 })
                        .bg(move || theme().primary),
                ),
        )
        .child(
            view()
                .flex_1()
                .overflow_hidden()
                .child(text(label).text_sm().whitespace_nowrap()),
        )
}

fn row_label(c: &FilterChoice, row: Row) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    match row {
        Row::All if c.searching() => "(Select All Search Results)".to_owned(),
        Row::All => "(Select All)".to_owned(),
        Row::Add => "Add current selection to filter".to_owned(),
        Row::Year(y) => y.to_string(),
        Row::Month(_, m) => MONTHS
            .get(m.saturating_sub(1) as usize)
            .map_or_else(|| m.to_string(), |m| (*m).to_owned()),
        Row::Item(i) => {
            let Some(item) = c.item(i) else {
                return String::new();
            };
            match item.date.and_then(|d| d.day) {
                Some(day) if !c.searching() => format!("{day:02}"),
                _ => item.text.replace(['\n', '\r'], " "),
            }
        }
        Row::Blanks => "(Blanks)".to_owned(),
    }
}
