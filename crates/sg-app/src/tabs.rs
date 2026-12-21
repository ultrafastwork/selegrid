//! The sheet tabs under the grid, as Excel's: a click shows a sheet, a
//! double-click renames it in place, a drag moves it, a right-click opens
//! the sheet menu (Insert, Delete, Rename, Move Left/Right, Tab Color,
//! Hide, Unhide); ◀ ▶ scroll the tabs and + adds a sheet. Everything goes
//! to the model as [`SheetAction`]s through the input queue.

use nsh_base::theme;
use nsh_core::element::desktop::MenuItem;
use nsh_core::element::input;
use nsh_core::prelude::*;

use crate::editing::Input;
use crate::grid::Grid;
use crate::ribbon::icons::Icon;
use crate::ribbon::spec::STANDARD_COLORS;
use crate::ribbon::view::glyph;
use crate::sheets::{SheetAction, SheetTab, TAB_THEME_COLORS, rgb_tab_color};
use sg_calc::SheetColor;

/// A tab as the strip shows it.
#[derive(Debug, Clone, PartialEq)]
struct Shown {
    tab: SheetTab,
    active: bool,
}

/// How far (points) a tab must be dragged to move.
const MOVE_SLOP: f32 = 12.0;

fn send(grid: Grid, action: SheetAction) {
    grid.send(Input::Sheet(action));
    grid.focus.focus();
}

/// The sheet menu for tab `index` (right-click).
fn sheet_menu(grid: Grid, index: u32, renaming: Signal<Option<(u32, String)>>) -> Vec<MenuItem> {
    let tabs = grid.model.with(|m| m.tabs().to_vec());
    let count = u32::try_from(tabs.len()).unwrap_or(0);
    let name = tabs
        .get(index as usize)
        .map(|t| t.name.clone())
        .unwrap_or_default();
    let set_color = move |color: Option<SheetColor>| {
        move || send(grid, SheetAction::Color(index, color.clone()))
    };
    let mut colors = vec![
        MenuItem::new("No Color").on_select(set_color(None)),
        MenuItem::separator(),
    ];
    colors.push(MenuItem::submenu(
        "Theme Colors",
        TAB_THEME_COLORS
            .iter()
            .map(|&(label, i)| {
                MenuItem::new(label).on_select(set_color(Some(SheetColor::Theme(i, 0.0))))
            })
            .collect::<Vec<_>>(),
    ));
    for &(label, rgb) in &STANDARD_COLORS {
        colors.push(MenuItem::new(label).on_select(set_color(Some(rgb_tab_color(rgb)))));
    }
    let hidden: Vec<MenuItem> = tabs
        .iter()
        .filter(|t| t.hidden)
        .map(|t| {
            let i = t.index;
            MenuItem::new(t.name.clone()).on_select(move || send(grid, SheetAction::Unhide(i)))
        })
        .collect();
    let mut items = vec![
        MenuItem::new("Insert Sheet\tShift+F11").on_select(move || {
            send(grid, SheetAction::Activate(index));
            send(grid, SheetAction::InsertBefore);
        }),
        MenuItem::new("Delete").on_select(move || send(grid, SheetAction::AskDelete(index))),
        MenuItem::new("Rename").on_select(move || renaming.set(Some((index, name.clone())))),
        MenuItem::new("Move Left")
            .disabled(index == 0)
            .on_select(move || {
                send(
                    grid,
                    SheetAction::Move {
                        from: index,
                        to: index.saturating_sub(1),
                    },
                )
            }),
        MenuItem::new("Move Right")
            .disabled(index + 1 >= count)
            .on_select(move || {
                send(
                    grid,
                    SheetAction::Move {
                        from: index,
                        to: index + 1,
                    },
                )
            }),
        MenuItem::submenu("Tab Color", colors),
        MenuItem::separator(),
        MenuItem::new("Hide").on_select(move || send(grid, SheetAction::Hide(index))),
    ];
    if hidden.is_empty() {
        items.push(MenuItem::new("Unhide...").disabled(true));
    } else {
        items.push(MenuItem::submenu("Unhide", hidden));
    }
    items
}

/// A strip button.
fn small_button(label: &'static str, icon: Icon, on_press: impl Fn() + 'static) -> View {
    view()
        .label(label)
        .w(px(24.0))
        .h(px(22.0))
        .items_center()
        .justify_center()
        .rounded(px(4.0))
        .hover(|s| s.bg(theme().accent))
        .on_press(on_press)
        .child(glyph(icon, 16.0))
}

/// The sheet tab strip. `renaming`: the tab being renamed and its text so
/// far (the ribbon starts it too).
pub fn sheet_tabs(grid: Grid, renaming: Signal<Option<(u32, String)>>) -> impl IntoElement {
    // How many visible tabs are scrolled off to the left.
    let offset = signal(0usize);
    // Each tab's frame (sheet index, x, width), for drags.
    let frames = stored(Vec::<(u32, f32, f32)>::new());
    let shown = computed(move || {
        let (tabs, active) = grid.read(|m| (m.tabs().to_vec(), m.sheet));
        tabs.into_iter()
            .filter(|t| !t.hidden)
            .map(|tab| Shown {
                active: tab.index == active,
                tab,
            })
            .collect::<Vec<_>>()
    });
    let visible = move || {
        let all = shown.get();
        let skip = offset.get().min(all.len().saturating_sub(1));
        all.into_iter().skip(skip).collect::<Vec<_>>()
    };
    let finish_rename = move || {
        if let Some((index, name)) = renaming.get_untracked() {
            renaming.set(None);
            send(grid, SheetAction::Rename(index, name));
        }
    };
    let tab = move |item: ReadSignal<Shown>, _: ReadSignal<usize>| {
        let index = move || item.get().tab.index;
        let is_renaming = move || renaming.get().is_some_and(|(i, _)| i == index());
        let label =
            view().child(text(move || SharedString::from(item.get().tab.name.clone())).text_sm());
        let editor = move || {
            crate::grid::bind("escape", move || {
                renaming.set(None);
                grid.focus.focus();
            });
            let name = renaming.get_untracked().map(|(_, n)| n).unwrap_or_default();
            crate::grid::open_selected(input(), &name)
                .w(px(120.0))
                .px_1()
                .text_sm()
                .border(px(1.0))
                .border_color(move || theme().ring)
                .auto_correct(false)
                .value(move || renaming.get().map(|(_, n)| n).unwrap_or_default())
                .on_change(move |text: &str| {
                    if let Some((i, _)) = renaming.get_untracked() {
                        renaming.set(Some((i, text.to_owned())));
                    }
                })
                .on_submit(move |_: &str| finish_rename())
                .on_blur(finish_rename)
        };
        view()
            .flex_col()
            .min_w(px(64.0))
            .px_3()
            .pt_1()
            .border_r(px(1.0))
            .border_color(move || theme().border)
            .bg(move || {
                if item.get().active {
                    theme().background
                } else {
                    theme().muted
                }
            })
            .hover(|s| s.bg(theme().accent))
            .on_layout(move |b: &Bounds<Points>| {
                let i = index();
                frames.with(|f| {
                    f.retain(|&(j, _, _)| j != i);
                    f.push((i, b.origin.x.0, b.size.width.0));
                });
            })
            .on_press_down(move |e: &PressEvent| {
                let i = index();
                if e.clicks >= 2 {
                    renaming.set(Some((i, item.get_untracked().tab.name)));
                } else {
                    send(grid, SheetAction::Activate(i));
                }
            })
            .on_context_menu(move |_: &ContextMenuEvent| {
                let i = index();
                send(grid, SheetAction::Activate(i));
                grid.show_menu(sheet_menu(grid, i, renaming));
            })
            .on_pan_start(move |_: &PanEvent| {})
            .on_pan_end(move |e: &PanEvent| {
                if e.cancelled || e.translation.x.0.abs() < MOVE_SLOP {
                    return;
                }
                let from = index();
                let to = frames.with(|f| {
                    let Some(&(_, x, w)) = f.iter().find(|&&(j, _, _)| j == from) else {
                        return from;
                    };
                    let center = x + w / 2.0 + e.translation.x.0;
                    // The new place: after every other tab whose middle is
                    // left of the dragged tab's middle.
                    let mut others: Vec<(u32, f32)> = f
                        .iter()
                        .filter(|&&(j, _, _)| j != from)
                        .map(|&(j, x, w)| (j, x + w / 2.0))
                        .collect();
                    others.sort_by_key(|a| a.0);
                    match others.iter().rev().find(|&&(_, mid)| mid < center) {
                        Some(&(j, _)) if j > from => j,
                        Some(&(j, _)) => j + 1,
                        None => others.first().map_or(from, |&(j, _)| j.min(from)),
                    }
                });
                send(grid, SheetAction::Move { from, to });
            })
            .child(when(is_renaming, editor).otherwise(move || label.clone()))
            .child(
                view()
                    .h(px(3.0))
                    .mt_1()
                    .bg(move || match item.get().tab.color {
                        Some(rgb) => AdaptiveColor::rgb(rgb, rgb),
                        None if item.get().active => theme().primary,
                        None => theme().muted,
                    }),
            )
    };
    view()
        .flex_row()
        .items_center()
        .gap_1()
        .px_1()
        .border_t(px(1.0))
        .border_color(move || theme().border)
        .child(small_button(
            "Scroll the sheets left",
            Icon::Previous,
            move || {
                offset.update(|o| *o = o.saturating_sub(1));
            },
        ))
        .child(small_button(
            "Scroll the sheets right",
            Icon::Next,
            move || {
                let n = shown.get_untracked().len();
                offset.update(|o| *o = (*o + 1).min(n.saturating_sub(1)));
            },
        ))
        .child(view().flex_row().flex_1().overflow_hidden().child(each(
            visible,
            |s: &Shown| (s.tab.index, s.tab.name.clone()),
            tab,
        )))
        .child(small_button("New sheet", Icon::Add, move || {
            send(grid, SheetAction::InsertAfter)
        }))
}
