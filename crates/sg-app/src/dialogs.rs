//! Our own windows over the grid (M8): the Sort window. NSH 0.10.1's
//! system dialogs hold only text and buttons on Windows, so these are
//! drawn in the app's window, as `modal()` roots: the keyboard stays in
//! them, Escape cancels and Enter is OK.

use nsh_base::theme;
use nsh_core::element::desktop::MenuItem;
use nsh_core::element::modal;
use nsh_core::prelude::*;
use sg_calc::{SortKey, SortOn};

use crate::chart_windows::chart_window;
use crate::colors;
use crate::data::{DataAction, Dialog, SortSpec, data_rows};
use crate::editing::Input;
use crate::filters::{CustomFilter, FilterAction, Relation, TopFilter};
use crate::format_windows::{cells_window, format_window};
use crate::grid::{Grid, bind_ok, open_selected};
use crate::printing::window::page_window;
use crate::ribbon::icons::{self, Icon};
use crate::ribbon::view::{glyph, hover};
use crate::rule_windows::{rule_window, rules_window};
use crate::valid_windows::validation_window;

/// The most columns the Sort window's menus list.
const MENU_COLUMNS: usize = 200;

/// The open window, if any.
pub fn dialogs(grid: Grid) -> impl IntoElement {
    dynamic(move || {
        grid.dialog
            .get()
            .map(|d| match d {
                Dialog::Sort(spec) => sort_window(grid, spec).into_element(),
                Dialog::CustomFilter(spec) => custom_filter_window(grid, spec).into_element(),
                Dialog::TopFilter(spec) => top_filter_window(grid, spec).into_element(),
                Dialog::Rule(draft) => rule_window(grid, *draft).into_element(),
                Dialog::Rules(list) => rules_window(grid, *list).into_element(),
                Dialog::Valid(draft) => validation_window(grid, *draft).into_element(),
                Dialog::Chart(draft) => chart_window(grid, *draft).into_element(),
                Dialog::Format(draft) => format_window(grid, *draft).into_element(),
                Dialog::Page(draft) => page_window(grid, *draft).into_element(),
                Dialog::Cells(choice) => cells_window(grid, choice).into_element(),
            })
            .into_iter()
            .collect::<Vec<_>>()
    })
}

/// A window with `title`, its `body`, and OK and Cancel. `focus_ok`: OK
/// has the keyboard at first (a window whose body takes it passes `false`).
pub fn window(
    grid: Grid,
    title: &'static str,
    width: f32,
    focus_ok: bool,
    ok: impl Fn() + Clone + 'static,
    body: impl IntoElement,
) -> impl IntoElement {
    let close = move || grid.close_dialog();
    window_with(grid, title, width, focus_ok, ok, close, body)
}

/// As [`window`], with what Cancel and Escape do.
pub fn window_with(
    grid: Grid,
    title: &'static str,
    width: f32,
    focus_ok: bool,
    ok: impl Fn() + Clone + 'static,
    close: impl Fn() + Copy + 'static,
    body: impl IntoElement,
) -> impl IntoElement {
    grid.in_message.set(false);
    let on_enter = ok.clone();
    effect(move || {
        if !grid.in_message.get() {
            bind_ok(grid, on_enter.clone());
        }
    });
    let ok_button = element_ref();
    let focusing = stored(None::<Spawned<()>>);
    if focus_ok {
        focusing.replace(Some(request_animation_frame(move |_| ok_button.focus())));
    }
    let cancel = move || {
        if !grid.menu_took_key() {
            close();
        }
    };
    modal().on_cancel(cancel).child(
        shade().child(
            card(width)
                .child(text(title).font_weight(FontWeight::SEMIBOLD))
                .child(
                    scroll()
                        .flex_shrink(1.0)
                        .min_h(px(0.0))
                        .child(view().flex_col().p(px(2.0)).child(body)),
                )
                .child(
                    view()
                        .flex_row()
                        .flex_shrink_0()
                        .justify_end()
                        .gap_2()
                        .child(primary("OK", ok).element_ref(&ok_button))
                        .child(button("Cancel", close)),
                ),
        ),
    )
}

/// What darkens the app under a window of ours, with the window in its
/// middle.
pub fn shade() -> View {
    view()
        .absolute()
        .inset(px(0.0))
        .p_2()
        .items_center()
        .justify_center()
        .bg(AdaptiveColor::rgb(0x000000, 0x000000).opacity(0.25))
}

/// A window of ours. In a small app window it narrows; a `scroll()` in it
/// that shrinks keeps its buttons in sight.
pub fn card(width: f32) -> View {
    view()
        .flex_col()
        .w(px(width))
        .max_w(Percentage(1.0))
        .max_h(Percentage(1.0))
        .p_4()
        .gap_3()
        .rounded(px(8.0))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().popover)
        .text_color(move || theme().popover_foreground)
        .shadow_md()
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
        // Tab reached it.
        .focus_visible(|s| s.border_color(theme().foreground))
}

pub fn button(label: &'static str, on_press: impl Fn() + 'static) -> View {
    framed()
        .label(label)
        .on_press(on_press)
        .child(text(label).text_sm().whitespace_nowrap())
}

/// The button that does what the window is for.
pub fn primary(label: &'static str, on_press: impl Fn() + 'static) -> View {
    button(label, on_press)
        .border_color(AdaptiveColor::from(colors::PRIMARY_EDGE))
        .bg(AdaptiveColor::from(colors::PRESSED))
        .hover(|s| s.bg(AdaptiveColor::from(colors::PRESSED_HOVER)))
}

/// A button with an icon, named `label` for screen readers.
pub fn icon_button(label: &'static str, icon: Icon, on_press: impl Fn() + 'static) -> View {
    framed()
        .label(label)
        .on_press(on_press)
        .child(glyph(icon, 16.0))
}

/// The box of something that can be ticked, `side` points wide.
pub fn tick_box(side: f32, on: impl Fn() -> bool + Copy + 'static) -> View {
    view()
        .w(px(side))
        .h(px(side))
        .items_center()
        .justify_center()
        .rounded(px(3.0))
        .border(px(1.0))
        .border_color(move || {
            if on() {
                theme().primary
            } else {
                theme().muted_foreground
            }
        })
        .bg(move || {
            if on() {
                theme().primary
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .text_color(move || theme().primary_foreground)
        .child(
            view()
                .opacity(move || if on() { 1.0_f32 } else { 0.0 })
                .child(glyph(Icon::Tick, 12.0)),
        )
}

/// The tabs of a window with several pages.
pub fn page_tabs<T: Copy + PartialEq + 'static>(
    page: Signal<T>,
    pages: &[(&'static str, T)],
) -> View {
    let mut tabs = view().flex_row().flex_wrap().gap_1();
    for &(name, which) in pages {
        tabs = tabs.child(
            view()
                .px_2()
                .h(px(26.0))
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .bg(move || {
                    if page.get() == which {
                        theme().accent
                    } else {
                        AdaptiveColor::TRANSPARENT
                    }
                })
                .hover(|s| s.bg(hover()))
                .label(name)
                .on_press(move || page.set(which))
                .child(text(name).text_sm()),
        );
    }
    tabs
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
        .child(tick_box(16.0, on))
        .child(text(label).text_sm().whitespace_nowrap())
}

/// One of a few choices, with a round mark.
pub fn radio(
    label: &'static str,
    on: impl Fn() -> bool + Copy + 'static,
    pick: impl Fn() + 'static,
) -> View {
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .label(label)
        .on_press(pick)
        .child(
            view()
                .w(px(16.0))
                .h(px(16.0))
                .items_center()
                .justify_center()
                .rounded(px(8.0))
                .border(px(1.0))
                .border_color(move || {
                    if on() {
                        theme().primary
                    } else {
                        theme().muted_foreground
                    }
                })
                .child(view().w(px(8.0)).h(px(8.0)).rounded(px(4.0)).bg(move || {
                    if on() {
                        theme().primary
                    } else {
                        AdaptiveColor::TRANSPARENT
                    }
                })),
        )
        .child(text(label).text_sm().whitespace_nowrap())
}

/// A cell of a row of columns: `width` points, less when the window is
/// narrow (all of a row's in proportion).
pub fn column(width: f32) -> View {
    view()
        .w(px(width))
        .flex_shrink(1.0)
        .min_w(px(0.0))
        .overflow_hidden()
}

/// A box showing a choice, with a menu of the others.
pub fn choice(
    grid: Grid,
    width: f32,
    shown: impl IntoReactive<SharedString>,
    items: impl Fn() -> Vec<MenuItem> + 'static,
) -> View {
    let at = element_ref();
    framed()
        .w(px(width))
        .max_w(Percentage(1.0))
        .flex_shrink(1.0)
        .min_w(px(0.0))
        .element_ref(&at)
        .on_press(move |e: &PressEvent| grid.show_menu_by(&at, e, (0.0, 28.0), items()))
        .child(
            view()
                .flex_1()
                .overflow_hidden()
                .child(text(shown).text_sm().whitespace_nowrap()),
        )
        .child(glyph(Icon::Opens, 10.0))
}

/// What a color level's order shows.
pub fn color_name(color: Option<u32>, font: bool) -> String {
    match color {
        Some(rgb) => format!("#{rgb:06X}"),
        None if font => "Automatic".to_owned(),
        None => "No Cell Color".to_owned(),
    }
}

/// A text box of a window.
pub fn field(width: f32) -> nsh_core::element::Input {
    nsh_core::element::input()
        .w(px(width))
        .max_w(Percentage(1.0))
        .flex_shrink(1.0)
        .min_w(px(0.0))
        .h(px(26.0))
        .px_1()
        .border(px(1.0))
        .border_color(move || theme().border)
        .text_sm()
        .select_text_on_focus(true)
        .auto_correct(false)
}

/// Excel's Custom AutoFilter window: one or two comparisons.
fn custom_filter_window(grid: Grid, start: CustomFilter) -> impl IntoElement {
    let (kind, header) = (start.kind, start.header.clone());
    let first = start.lines[0].1.clone();
    let spec = signal(start);
    let ok = move || {
        let spec = spec.get_untracked();
        grid.close_dialog();
        grid.send(Input::Data(DataAction::Filter(FilterAction::SetCustom(
            spec,
        ))));
    };
    let line = move |i: usize| {
        let relation =
            move || spec.with(|s| SharedString::from(s.lines[i].0.map_or("", |r| r.name(kind))));
        let items = move || {
            let now = spec.with_untracked(|s| s.lines[i].0);
            let none = MenuItem::new("(none)")
                .checked(now.is_none())
                .on_select(move || spec.update(|s| s.lines[i].0 = None));
            std::iter::once(none)
                .chain(Relation::ALL.into_iter().map(|r| {
                    MenuItem::new(r.name(kind))
                        .checked(now == Some(r))
                        .on_select(move || spec.update(|s| s.lines[i].0 = Some(r)))
                }))
                .collect()
        };
        let value = field(230.0)
            .value(move || spec.with(|s| s.lines[i].1.clone()))
            .on_change(move |t: &str| spec.update(|s| s.lines[i].1 = t.to_owned()));
        view()
            .flex_row()
            .gap_2()
            .child(choice(grid, 200.0, relation, items))
            .child(if i == 0 {
                open_selected(value, &first)
            } else {
                value
            })
    };
    let body = view()
        .flex_col()
        .gap_2()
        .child(text("Show rows where:").text_sm())
        .child(text(header).text_sm().font_weight(FontWeight::SEMIBOLD))
        .child(line(0))
        .child(
            view()
                .flex_row()
                .gap_4()
                .child(radio(
                    "And",
                    move || spec.with(|s| s.and),
                    move || spec.update(|s| s.and = true),
                ))
                .child(radio(
                    "Or",
                    move || spec.with(|s| !s.and),
                    move || spec.update(|s| s.and = false),
                )),
        )
        .child(line(1))
        .child(text("Use ? to represent any single character").text_xs())
        .child(text("Use * to represent any series of characters").text_xs());
    window(grid, "Custom AutoFilter", 480.0, false, ok, body)
}

/// Excel's Top 10 AutoFilter window.
fn top_filter_window(grid: Grid, start: TopFilter) -> impl IntoElement {
    let count = start.count.clone();
    let spec = signal(start);
    let ok = move || {
        let spec = spec.get_untracked();
        match spec.criteria() {
            Ok(criteria) => {
                grid.close_dialog();
                let set = FilterAction::Set(spec.col, Some(criteria));
                grid.send(Input::Data(DataAction::Filter(set)));
            }
            Err(why) => grid.update(|m| m.refuse(&why)),
        }
    };
    let pick = move |names: [&'static str; 2],
                     get: fn(&TopFilter) -> bool,
                     set: fn(&mut TopFilter, bool)| {
        let shown = move || SharedString::from(names[usize::from(spec.with(get))]);
        choice(grid, 100.0, shown, move || {
            let now = usize::from(spec.with_untracked(get));
            names
                .into_iter()
                .enumerate()
                .map(|(i, name)| {
                    MenuItem::new(name)
                        .checked(i == now)
                        .on_select(move || spec.update(|s| set(s, i == 1)))
                })
                .collect()
        })
    };
    let body = view()
        .flex_row()
        .items_center()
        .gap_2()
        .child(text("Show").text_sm())
        .child(pick(["Bottom", "Top"], |s| s.top, |s, on| s.top = on))
        .child(open_selected(
            field(70.0)
                .value(move || spec.with(|s| s.count.clone()))
                .on_change(move |t: &str| spec.update(|s| s.count = t.to_owned())),
            &count,
        ))
        .child(pick(
            ["Items", "Percent"],
            |s| s.percent,
            |s, on| s.percent = on,
        ));
    window(grid, "Top 10 AutoFilter", 380.0, false, ok, body)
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
                .flex_wrap()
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
                .child(column(70.0).child(text("")))
                .child(column(220.0).child(text("Column").text_xs()))
                .child(column(130.0).child(text("Sort On").text_xs()))
                .child(column(190.0).child(text("Order").text_xs())),
        )
        .child(view().flex_col().gap_2().child(rows))
        .child(check(
            "Case sensitive",
            move || spec.with(|s| s.match_case),
            move || spec.update(|s| s.match_case = !s.match_case),
        ));
    window(grid, "Sort", 680.0, true, ok, body)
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
            column(70.0)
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
