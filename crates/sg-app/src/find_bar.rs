//! Find and Replace (Ctrl+F, Ctrl+H) and Go To (F5, Ctrl+G) as strips
//! under the formula bar, with Excel's options: Match case, Match entire
//! cell contents, Within Sheet or Workbook, Look in Formulas or Values.
//! NSH 0.10.1 draws no text field in its dialogs on Windows, so these are
//! ours. The work is the model's ([`crate::sheets`]).

use nsh_base::theme;
use nsh_core::element::desktop::MenuItem;
use nsh_core::element::input;
use nsh_core::prelude::*;
use sg_core::find::{FindOptions, LookIn};

use crate::colors;
use crate::editing::Input;
use crate::grid::Grid;
use crate::ribbon::icons::Icon;
use crate::ribbon::view::{glyph, hover};
use crate::sheets::FindAction;

/// Which strip is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Find,
    Replace,
    GoTo,
}

/// A strip button; `on` shows it pressed.
fn button(
    label: impl Fn() -> SharedString + 'static,
    on: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> View {
    view()
        .flex_row()
        .items_center()
        .gap_1()
        .px_2()
        .py_1()
        .rounded(px(4.0))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || {
            if on() {
                colors::PRESSED.into()
            } else {
                theme().background
            }
        })
        .hover(|s| s.bg(hover()))
        .on_press(on_press)
        .child(text(label).text_sm())
}

fn fixed(s: &'static str) -> impl Fn() -> SharedString + 'static {
    move || SharedString::from(s)
}

fn field(width: f32) -> nsh_core::element::Input {
    input()
        .w(px(width))
        .px_1()
        .border(px(1.0))
        .border_color(move || theme().border)
        .text_sm()
        .select_text_on_focus(true)
        .auto_correct(false)
}

/// The strip of `open`'s panel, if any.
pub fn panels(grid: Grid, open: Signal<Option<Panel>>) -> impl IntoElement {
    let options = signal(FindOptions::default());
    let with = signal(String::new());
    view()
        .flex_col()
        .child(when(
            move || matches!(open.get(), Some(Panel::Find | Panel::Replace)),
            move || find_strip(grid, open, options, with),
        ))
        .child(when(
            move || open.get() == Some(Panel::GoTo),
            move || go_to_strip(grid, open),
        ))
}

fn close(grid: Grid, open: Signal<Option<Panel>>) {
    open.set(None);
    grid.find_box.replace(None);
    grid.focus.focus();
}

fn find_strip(
    grid: Grid,
    open: Signal<Option<Panel>>,
    options: Signal<FindOptions>,
    with: Signal<String>,
) -> impl IntoElement {
    crate::grid::bind("escape", move || close(grid, open));
    let find_box = element_ref();
    grid.find_box.replace(Some(find_box));
    let replacing = move || open.get() == Some(Panel::Replace);
    let act = move |action: FindAction| {
        let mut o = options.get_untracked();
        if open.get_untracked() == Some(Panel::Replace) {
            // Excel's Replace looks in formulas only.
            o.look_in = LookIn::Formulas;
        }
        if o.what.is_empty() {
            return;
        }
        grid.send(Input::Find { options: o, action });
    };
    let toggle =
        move |label: &'static str, get: fn(&FindOptions) -> bool, flip: fn(&mut FindOptions)| {
            button(
                fixed(label),
                move || get(&options.get()),
                move || options.update(flip),
            )
        };
    let mut strip = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .border_b(px(1.0))
        .border_color(move || theme().border)
        .child(text("Find what:").text_sm())
        .child(
            crate::grid::open_selected_as(field(200.0), &options.get_untracked().what, find_box)
                .value(move || options.get().what)
                .on_change(move |t: &str| options.update(|o| o.what = t.to_owned()))
                .on_submit(move |_: &str| act(FindAction::Next { backwards: false })),
        )
        .child(when(replacing, move || {
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(text("Replace with:").text_sm())
                .child(
                    field(200.0)
                        .value(move || with.get())
                        .on_change(move |t: &str| with.set(t.to_owned()))
                        .on_submit(move |_: &str| act(FindAction::Replace(with.get_untracked()))),
                )
        }))
        .child(toggle(
            "Match case",
            |o| o.match_case,
            |o| o.match_case = !o.match_case,
        ))
        .child(toggle(
            "Match entire cell contents",
            |o| o.whole_cell,
            |o| o.whole_cell = !o.whole_cell,
        ))
        .child(button(
            move || {
                SharedString::from(if options.get().workbook {
                    "Within: Workbook"
                } else {
                    "Within: Sheet"
                })
            },
            || false,
            move || options.update(|o| o.workbook = !o.workbook),
        ));
    strip = strip
        .child(when(
            move || !replacing(),
            move || {
                button(
                    move || {
                        SharedString::from(match options.get().look_in {
                            LookIn::Formulas => "Look in: Formulas",
                            LookIn::Values => "Look in: Values",
                        })
                    },
                    || false,
                    move || {
                        options.update(|o| {
                            o.look_in = match o.look_in {
                                LookIn::Formulas => LookIn::Values,
                                LookIn::Values => LookIn::Formulas,
                            }
                        })
                    },
                )
            },
        ))
        .child(button(
            fixed("Find Previous"),
            || false,
            move || act(FindAction::Next { backwards: true }),
        ))
        .child(button(
            fixed("Find Next"),
            || false,
            move || act(FindAction::Next { backwards: false }),
        ))
        .child(when(replacing, move || {
            view()
                .flex_row()
                .gap_2()
                .child(button(
                    fixed("Replace"),
                    || false,
                    move || act(FindAction::Replace(with.get_untracked())),
                ))
                .child(button(
                    fixed("Replace All"),
                    || false,
                    move || act(FindAction::ReplaceAll(with.get_untracked())),
                ))
        }))
        .child(button(fixed("Close"), || false, move || close(grid, open)));
    strip
}

fn go_to_strip(grid: Grid, open: Signal<Option<Panel>>) -> impl IntoElement {
    crate::grid::bind("escape", move || close(grid, open));
    grid.find_box.replace(None);
    let typed = signal(String::new());
    let go = move |text: String| {
        if text.trim().is_empty() {
            return;
        }
        open.set(None);
        grid.send(Input::NameBox(text));
        grid.focus.focus();
    };
    let names = move || {
        let names = grid.model.with(|m| m.defined_names());
        if names.is_empty() {
            return vec![MenuItem::new("(no defined names)").disabled(true)];
        }
        names
            .into_iter()
            .map(|n| {
                let target = n.clone();
                MenuItem::new(n).on_select(move || go(target.clone()))
            })
            .collect()
    };
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .border_b(px(1.0))
        .border_color(move || theme().border)
        .child(text("Go to Reference:").text_sm())
        .child(
            crate::grid::open_selected(field(240.0), &typed.get_untracked())
                .value(move || typed.get())
                .on_change(move |t: &str| typed.set(t.to_owned()))
                .on_submit(move |t: &str| go(t.to_owned())),
        )
        .child(
            button(
                fixed("Names"),
                || false,
                move || {
                    grid.show_menu(names());
                },
            )
            .child(glyph(Icon::Opens, 10.0)),
        )
        .child(button(
            fixed("OK"),
            || false,
            move || go(typed.get_untracked()),
        ))
        .child(button(fixed("Cancel"), || false, move || close(grid, open)))
}
