//! Our own windows over the grid (M8): the Sort window. NSH 0.10.1's
//! system dialogs hold only text and buttons on Windows, so these are
//! drawn in the app's window, as `modal()` roots: the keyboard stays in
//! them, Escape cancels and Enter is OK.

use fs_calc::{SortKey, SortOn};
use nsh_base::theme;
use nsh_core::element::desktop::MenuItem;
use nsh_core::element::modal;
use nsh_core::prelude::*;

use crate::data::{DataAction, Dialog, SortSpec, data_rows};
use crate::editing::Input;
use crate::grid::Grid;
use crate::ribbon::icons;
use crate::ribbon::view::hover;

/// The most columns the Sort window's menus list.
const MENU_COLUMNS: usize = 200;

/// The open window, if any.
pub fn dialogs(grid: Grid) -> impl IntoElement {
    dynamic(move || {
        grid.dialog
            .get()
            .map(|d| match d {
                Dialog::Sort(spec) => sort_window(grid, spec).into_element(),
            })
            .into_iter()
            .collect::<Vec<_>>()
    })
}

/// A window with `title`, its `body`, and OK and Cancel.
pub fn window(
    grid: Grid,
    title: &'static str,
    width: f32,
    ok: impl Fn() + Clone + 'static,
    body: impl IntoElement,
) -> impl IntoElement {
    let enter = ok.clone();
    crate::grid::bind("enter", move || {
        if !grid.menu_is_open() {
            enter();
        }
    });
    modal().on_cancel(move || grid.close_dialog()).child(
        view()
            .absolute()
            .inset(px(0.0))
            .items_center()
            .justify_center()
            .bg(AdaptiveColor::rgb(0x000000, 0x000000).opacity(0.25))
            .child(
                view()
                    .flex_col()
                    .w(px(width))
                    .p_4()
                    .gap_3()
                    .rounded(px(8.0))
                    .border(px(1.0))
                    .border_color(move || theme().border)
                    .bg(move || theme().background)
                    .text_color(move || theme().foreground)
                    .shadow_md()
                    .child(text(title).font_weight(FontWeight::SEMIBOLD))
                    .child(body)
                    .child(
                        view()
                            .flex_row()
                            .justify_end()
                            .gap_2()
                            .child(button("OK", ok))
                            .child(button("Cancel", move || grid.close_dialog())),
                    ),
            ),
    )
}

fn framed() -> View {
    view()
        .flex_row()
        .items_center()
        .justify_center()
        .gap_1()
        .h(px(26.0))
        .px_2()
        .rounded(px(4.0))
        .border(px(1.0))
        .border_color(move || theme().border)
        .hover(|s| s.bg(hover()))
}

pub fn button(label: &'static str, on_press: impl Fn() + 'static) -> View {
    framed()
        .label(label)
        .on_press(on_press)
        .child(text(label).text_sm().whitespace_nowrap())
}

/// A box to tick with its label.
pub fn check(
    label: &'static str,
    on: impl Fn() -> bool + Copy + 'static,
    flip: impl Fn() + 'static,
) -> View {
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .label(label)
        .on_press(flip)
        .child(
            view()
                .w(px(16.0))
                .h(px(16.0))
                .items_center()
                .justify_center()
                .rounded(px(3.0))
                .border(px(1.0))
                .border_color(move || theme().muted_foreground)
                .child(text(move || SharedString::from(if on() { "✓" } else { "" })).text_xs()),
        )
        .child(text(label).text_sm().whitespace_nowrap())
}

/// A box showing a choice, with a menu of the others.
pub fn choice(
    grid: Grid,
    width: f32,
    shown: impl IntoReactive<SharedString>,
    items: impl Fn() -> Vec<MenuItem> + 'static,
) -> View {
    framed()
        .w(px(width))
        .on_press(move |e: &PressEvent| {
            let at = Point {
                x: Points(e.page_position.x.0 - e.position.x.0),
                y: Points(e.page_position.y.0 - e.position.y.0 + 28.0),
            };
            grid.show_menu_at(items(), Some(at), || {});
        })
        .child(
            view()
                .flex_1()
                .overflow_hidden()
                .child(text(shown).text_sm().whitespace_nowrap()),
        )
        .child(text("▾").text_xs())
}

/// What a color level's order shows.
fn color_name(color: Option<u32>, font: bool) -> String {
    match color {
        Some(rgb) => format!("#{rgb:06X}"),
        None if font => "Automatic".to_owned(),
        None => "No Cell Color".to_owned(),
    }
}

/// Excel's Sort window: levels of column, what to sort on, and order.
fn sort_window(grid: Grid, start: SortSpec) -> impl IntoElement {
    let spec = signal(start);
    // The level its buttons act on.
    let at = signal(0_usize);
    let ok = move || {
        let spec = spec.get_untracked();
        grid.close_dialog();
        grid.send(Input::Data(DataAction::ApplySort(spec)));
    };
    let add = move || {
        spec.update(|s| {
            let used: Vec<u32> = s.levels.iter().map(|l| l.col).collect();
            let free = (s.range.left..=s.range.right).find(|c| !used.contains(c));
            s.levels.push(SortKey {
                col: free.unwrap_or(s.range.left),
                descending: false,
                on: SortOn::Values,
            });
        });
        at.set(spec.with_untracked(|s| s.levels.len() - 1));
    };
    let delete = move || {
        let i = at.get_untracked();
        spec.update(|s| {
            if s.levels.len() > 1 && i < s.levels.len() {
                s.levels.remove(i);
            }
        });
        at.set(i.min(spec.with_untracked(|s| s.levels.len() - 1)));
    };
    let shift = move |up: bool| {
        let i = at.get_untracked();
        let count = spec.with_untracked(|s| s.levels.len());
        let to = if up {
            i.checked_sub(1)
        } else {
            Some(i + 1).filter(|&t| t < count)
        };
        if let Some(to) = to {
            spec.update(|s| s.levels.swap(i, to));
            at.set(to);
        }
    };
    let rows = dynamic(move || {
        let s = spec.get();
        (0..s.levels.len())
            .map(|i| sort_level(grid, spec, at, &s, i).into_element())
            .collect::<Vec<_>>()
    });
    let body = view()
        .flex_col()
        .gap_3()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(button("Add Level", add))
                .child(button("Delete Level", delete))
                .child(button("Move Up", move || shift(true)))
                .child(button("Move Down", move || shift(false)))
                .child(view().flex_1())
                .child(check(
                    "My data has headers",
                    move || spec.with(|s| s.header),
                    move || spec.update(|s| s.header = !s.header),
                )),
        )
        .child(
            view()
                .flex_row()
                .gap_2()
                .child(view().w(px(70.0)).child(text("")))
                .child(view().w(px(220.0)).child(text("Column").text_xs()))
                .child(view().w(px(130.0)).child(text("Sort On").text_xs()))
                .child(view().w(px(190.0)).child(text("Order").text_xs())),
        )
        .child(view().flex_col().gap_2().child(rows))
        .child(check(
            "Case sensitive",
            move || spec.with(|s| s.match_case),
            move || spec.update(|s| s.match_case = !s.match_case),
        ));
    window(grid, "Sort", 680.0, ok, body)
}

fn sort_level(
    grid: Grid,
    spec: Signal<SortSpec>,
    at: Signal<usize>,
    s: &SortSpec,
    i: usize,
) -> impl IntoElement {
    let level = s.levels[i];
    let set = move |change: &dyn Fn(&mut SortKey)| {
        at.set(i);
        spec.update(|s| {
            if let Some(level) = s.levels.get_mut(i) {
                change(level);
            }
        });
    };
    let (columns, kind) = grid
        .model
        .with(|m| (m.sort_columns(s), m.column_kind(data_rows(s), level.col)));
    let name = columns
        .iter()
        .find(|(c, _)| *c == level.col)
        .map(|(_, n)| n.clone())
        .unwrap_or_default();
    let column_items = move || {
        columns
            .iter()
            .take(MENU_COLUMNS)
            .map(|(col, name)| {
                let col = *col;
                MenuItem::new(name.clone())
                    .checked(col == level.col)
                    .on_select(move || {
                        set(&|l: &mut SortKey| {
                            l.col = col;
                            l.on = SortOn::Values;
                        });
                    })
            })
            .collect()
    };
    let on_name = match level.on {
        SortOn::Values => "Cell Values",
        SortOn::Fill(_) => "Cell Color",
        SortOn::FontColor(_) => "Font Color",
    };
    let range = data_rows(s);
    let colors = move |font: bool| grid.model.with(|m| m.column_colors(range, level.col, font));
    let on_items = move || {
        let item = |label: &'static str, on: SortOn| {
            MenuItem::new(label)
                .checked(label == on_name)
                .on_select(move || {
                    set(&|l: &mut SortKey| {
                        l.on = on;
                        l.descending = false;
                    });
                })
        };
        let first = |font: bool| {
            let colors = colors(font);
            colors.iter().find(|c| c.is_some()).copied().flatten()
        };
        vec![
            item("Cell Values", SortOn::Values),
            item("Cell Color", SortOn::Fill(first(false))),
            item("Font Color", SortOn::FontColor(first(true))),
        ]
    };
    let orders = kind.orders();
    let order = usize::from(level.descending);
    let order_name = match level.on {
        SortOn::Values => orders[order].to_owned(),
        SortOn::Fill(c) | SortOn::FontColor(c) => format!(
            "{} {}",
            color_name(c, matches!(level.on, SortOn::FontColor(_))),
            ["On Top", "On Bottom"][order]
        ),
    };
    let order_items = move || match level.on {
        SortOn::Values => orders
            .into_iter()
            .enumerate()
            .map(|(k, label)| {
                MenuItem::new(label).checked(k == order).on_select(move || {
                    set(&|l: &mut SortKey| l.descending = k == 1);
                })
            })
            .collect(),
        SortOn::Fill(current) | SortOn::FontColor(current) => {
            let font = matches!(level.on, SortOn::FontColor(_));
            let mut items: Vec<MenuItem> = colors(font)
                .into_iter()
                .map(|color| {
                    let item = MenuItem::new(color_name(color, font))
                        .checked(color == current)
                        .on_select(move || {
                            set(&|l: &mut SortKey| {
                                l.on = if font {
                                    SortOn::FontColor(color)
                                } else {
                                    SortOn::Fill(color)
                                };
                            });
                        });
                    match color {
                        Some(rgb) => item.icon(icons::swatch(rgb)),
                        None => item,
                    }
                })
                .collect();
            items.push(MenuItem::separator());
            for (k, label) in ["On Top", "On Bottom"].into_iter().enumerate() {
                items.push(MenuItem::new(label).checked(k == order).on_select(move || {
                    set(&|l: &mut SortKey| l.descending = k == 1);
                }));
            }
            items
        }
    };
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .rounded(px(4.0))
        .bg(move || {
            if at.get() == i {
                theme().accent
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .on_press(move || at.set(i))
        .child(
            view()
                .w(px(70.0))
                .pl(px(6.0))
                .child(text(if i == 0 { "Sort by" } else { "Then by" }).text_sm()),
        )
        .child(choice(grid, 220.0, SharedString::from(name), column_items))
        .child(choice(grid, 130.0, SharedString::from(on_name), on_items))
        .child(choice(
            grid,
            190.0,
            SharedString::from(order_name),
            order_items,
        ))
}
