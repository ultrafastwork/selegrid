//! What data validation shows (M8): its window, the list under a cell and
//! the message beside it. What they hold and ask is [`crate::valid`]'s work.

use fs_calc::cond::CellOp;
use fs_calc::{AlertStyle, ValidKind};
use nsh_base::theme;
use nsh_core::element::desktop::MenuItem;
use nsh_core::element::list;
use nsh_core::prelude::*;

use crate::data::DataAction;
use crate::dialogs::{button, check, choice, field, window};
use crate::editing::Input;
use crate::grid::{Grid, open_selected};
use crate::ribbon::view::hover;
use crate::valid::{ListChoice, PROMPT_WIDTH, Prompt, ValidAction, ValidDraft, value_names};

const PAGES: [&str; 3] = ["Settings", "Input Message", "Error Alert"];

fn label(t: &'static str) -> impl IntoElement {
    text(t).text_sm().whitespace_nowrap()
}

/// A line of the window: a name and what it is for.
fn row(name: &'static str) -> View {
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .child(view().w(px(90.0)).child(label(name)))
}

/// A text box on one of the draft's texts.
fn typed(
    draft: Signal<ValidDraft>,
    get: fn(&ValidDraft) -> &String,
    set: fn(&mut ValidDraft) -> &mut String,
) -> nsh_core::element::Input {
    field(330.0)
        .value(move || draft.with(|d| get(d).clone()))
        .on_change(move |t: &str| draft.update(|d| t.clone_into(set(d))))
}

/// A box for a message of several lines. Enter starts a line there.
fn message(
    grid: Grid,
    draft: Signal<ValidDraft>,
    get: fn(&ValidDraft) -> &String,
    set: fn(&mut ValidDraft) -> &mut String,
) -> impl IntoElement {
    let keys = element_ref();
    keys.on_focus_in(move || grid.in_message.set(true));
    keys.on_focus_out(move || grid.in_message.set(false));
    typed(draft, get, set)
        .element_ref(&keys)
        .multiline(true)
        .h(px(84.0))
        .py(px(3.0))
        .select_text_on_focus(false)
}

/// The Data Validation window.
pub fn validation_window(grid: Grid, start: ValidDraft) -> impl IntoElement {
    let page = signal(0_usize);
    let draft = signal(start);
    let first = stored(true);
    let ok = move || {
        let draft = Box::new(draft.get_untracked());
        grid.close_dialog_then(Input::Data(DataAction::Valid(ValidAction::Apply {
            draft,
            sure: false,
        })));
    };
    let mut tabs = view().flex_row().gap_1();
    for (i, name) in PAGES.into_iter().enumerate() {
        tabs = tabs.child(
            view()
                .px_2()
                .h(px(26.0))
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .bg(move || {
                    if page.get() == i {
                        theme().accent
                    } else {
                        AdaptiveColor::TRANSPARENT
                    }
                })
                .hover(|s| s.bg(hover()))
                .label(name)
                .on_press(move || page.set(i))
                .child(text(name).text_sm()),
        );
    }
    let shown = dynamic(move || {
        vec![match page.get() {
            0 => settings(grid, draft, first.replace(false)).into_element(),
            1 => prompt_page(grid, draft).into_element(),
            _ => alert_page(grid, draft).into_element(),
        }]
    });
    let body = view()
        .flex_col()
        .gap_3()
        .child(tabs)
        .child(view().flex_col().h(px(210.0)).child(shown))
        .child(view().flex_row().child(button("Clear All", move || {
            draft.update(ValidDraft::clear);
        })));
    window(grid, "Data Validation", 470.0, false, ok, body)
}

/// What the cells accept.
fn settings(grid: Grid, draft: Signal<ValidDraft>, opening: bool) -> View {
    let kinds = move || {
        let now = draft.with_untracked(|d| d.rule.kind);
        ValidKind::ALL
            .into_iter()
            .map(|k| {
                MenuItem::new(k.label())
                    .checked(k == now)
                    .on_select(move || draft.update(|d| d.rule.kind = k))
            })
            .collect()
    };
    let ops = move || {
        let now = draft.with_untracked(|d| d.rule.op);
        CellOp::ALL
            .into_iter()
            .map(|op| {
                MenuItem::new(op.label())
                    .checked(op == now)
                    .on_select(move || draft.update(|d| d.rule.op = op))
            })
            .collect()
    };
    let has_old = draft.with_untracked(|d| d.old.is_some());
    let shape = computed(move || draft.with(|d| (d.rule.kind, d.rule.op)));
    let fields = dynamic(move || {
        let (kind, op) = shape.get();
        let mut rows: Vec<AnyElement> = Vec::new();
        if kind.compares() {
            let shown = move || SharedString::from(draft.with(|d| d.rule.op.label()));
            rows.push(
                row("Data:")
                    .child(choice(grid, 210.0, shown, ops))
                    .into_element(),
            );
        }
        if kind == ValidKind::List {
            rows.push(
                row("")
                    .child(check(
                        "In-cell dropdown",
                        move || draft.with(|d| d.rule.dropdown),
                        move || draft.update(|d| d.rule.dropdown = !d.rule.dropdown),
                    ))
                    .into_element(),
            );
        }
        let (a, b) = value_names(kind, op);
        if kind != ValidKind::Any {
            let text = draft.with_untracked(|d| d.a.clone());
            let input = typed(draft, |d| &d.a, |d| &mut d.a);
            let input = if opening {
                open_selected(input, &text)
            } else {
                input
            };
            rows.push(row(a).child(input).into_element());
        }
        if let Some(b) = b {
            rows.push(
                row(b)
                    .child(typed(draft, |d| &d.b, |d| &mut d.b))
                    .into_element(),
            );
        }
        if kind == ValidKind::List {
            rows.push(
                row("")
                    .child(
                        text("Items with commas between them, or cells: =$F$1:$F$9")
                            .text_xs()
                            .text_color(move || theme().muted_foreground),
                    )
                    .into_element(),
            );
        }
        rows
    });
    let shown = move || SharedString::from(draft.with(|d| d.rule.kind.label()));
    view()
        .flex_col()
        .gap_2()
        .child(
            row("Allow:")
                .child(choice(grid, 160.0, shown, kinds))
                .child(check(
                    "Ignore blank",
                    move || draft.with(|d| d.rule.allow_blank),
                    move || draft.update(|d| d.rule.allow_blank = !d.rule.allow_blank),
                )),
        )
        .child(view().flex_col().gap_2().child(fields))
        .child(when(
            move || has_old,
            move || {
                check(
                    "Apply these changes to all other cells with the same settings",
                    move || draft.with(|d| d.everywhere),
                    move || draft.update(|d| d.everywhere = !d.everywhere),
                )
            },
        ))
}

fn prompt_page(grid: Grid, draft: Signal<ValidDraft>) -> View {
    view()
        .flex_col()
        .gap_2()
        .child(check(
            "Show input message when cell is selected",
            move || draft.with(|d| d.rule.show_prompt),
            move || draft.update(|d| d.rule.show_prompt = !d.rule.show_prompt),
        ))
        .child(row("Title:").child(typed(
            draft,
            |d| &d.rule.prompt_title,
            |d| &mut d.rule.prompt_title,
        )))
        .child(row("Input message:").items_start().child(message(
            grid,
            draft,
            |d| &d.rule.prompt,
            |d| &mut d.rule.prompt,
        )))
}

fn alert_page(grid: Grid, draft: Signal<ValidDraft>) -> View {
    let styles = move || {
        let now = draft.with_untracked(|d| d.rule.alert);
        AlertStyle::ALL
            .into_iter()
            .map(|s| {
                MenuItem::new(s.label())
                    .checked(s == now)
                    .on_select(move || draft.update(|d| d.rule.alert = s))
            })
            .collect()
    };
    let shown = move || SharedString::from(draft.with(|d| d.rule.alert.label()));
    view()
        .flex_col()
        .gap_2()
        .child(check(
            "Show error alert after invalid data is entered",
            move || draft.with(|d| d.rule.show_error),
            move || draft.update(|d| d.rule.show_error = !d.rule.show_error),
        ))
        .child(row("Style:").child(choice(grid, 160.0, shown, styles)))
        .child(row("Title:").child(typed(
            draft,
            |d| &d.rule.error_title,
            |d| &mut d.rule.error_title,
        )))
        .child(row("Error message:").items_start().child(message(
            grid,
            draft,
            |d| &d.rule.error,
            |d| &mut d.rule.error,
        )))
}

// ----- The list ------------------------------------------------------------

const LINE: f32 = 22.0;
/// The lines a list shows at once, as in Excel.
const LINES: usize = 8;

/// The open list of a cell, if any.
pub fn cell_list(grid: Grid) -> impl IntoElement {
    dynamic(move || {
        grid.valid_list
            .get()
            .map(|choice| open_list(grid, choice).into_element())
            .into_iter()
            .collect::<Vec<_>>()
    })
}

fn open_list(grid: Grid, start: ListChoice) -> impl IntoElement {
    let ListChoice { items, at, cell } = start;
    let count = items.len();
    let items = stored(items);
    let at = signal(at);
    let anchor = element_ref();
    let keys = element_ref();
    let rows = element_ref();
    let show = move |i: usize, middle: bool| {
        if count > LINES {
            let place = if middle { 50.0 } else { 0.0 };
            let first = if middle {
                i
            } else {
                // Only as far as it takes to show the line.
                i.saturating_sub(LINES - 1)
            };
            rows.scroll_to_index(
                u32::try_from(first).unwrap_or(0),
                Percentage(place),
                Points(0.0),
                false,
            );
        }
    };
    let pick = move |i: usize| {
        let Some(input) = items.with(|l| l.get(i).map(|item| item.input.clone())) else {
            return grid.close_list();
        };
        grid.close_list_then(Input::Data(DataAction::Valid(ValidAction::Pick(input))));
    };
    let opened = stored(None::<Spawned<()>>);
    opened.replace(Some(request_animation_frame(move |_| {
        keys.focus();
        show(at.get_untracked(), true);
    })));
    let step = move |by: isize| {
        let last = count.saturating_sub(1);
        let new = at.get_untracked().saturating_add_signed(by).min(last);
        at.set(new);
        show(new, true);
    };
    let values = list(
        move || count,
        move |place| {
            let i = move || place.index();
            let name = move || {
                let shown = items.with(|l| l.get(i()).map(|item| item.shown.clone()));
                SharedString::from(shown.unwrap_or_default().replace(['\n', '\r'], " "))
            };
            view()
                .flex_row()
                .items_center()
                .h(px(LINE))
                .px_2()
                .bg(move || {
                    if at.get() == i() {
                        theme().accent
                    } else {
                        AdaptiveColor::TRANSPARENT
                    }
                })
                .on_mouse_enter(move |_: &MouseEvent| at.set(i()))
                .on_press(move || pick(i()))
                .child(text(name).text_sm().whitespace_nowrap())
        },
    )
    .element_ref(&rows)
    .estimated_item_size(px(LINE))
    .h(px(LINE * count.clamp(1, LINES) as f32));
    let width = (cell.w as f32 + 17.0).max(90.0);
    view()
        .absolute()
        .left(px(cell.x as f32))
        .top(px(cell.y as f32))
        .w(px(cell.w as f32))
        .h(px(cell.h as f32))
        .element_ref(&anchor)
        .child(
            overlay()
                .anchor(&anchor)
                .placement(Placement::Bottom)
                .align(Align::Start)
                .on_press_outside(move |_: &Point<Points>| grid.close_list())
                .on_cancel(move || grid.close_list())
                .child(
                    view()
                        .flex_col()
                        .w(px(width))
                        .border(px(1.0))
                        .border_color(move || theme().border)
                        .bg(move || theme().background)
                        .text_color(move || theme().foreground)
                        .shadow_md()
                        .focusable(true)
                        .element_ref(&keys)
                        .capture_keys(|| KeyCapture::All)
                        .on_key_down(move |e: &KeyEvent| match e.key.as_ref() {
                            "ArrowUp" if e.modifiers.alt => grid.close_list(),
                            "ArrowDown" if !e.modifiers.alt => step(1),
                            "ArrowUp" => step(-1),
                            "PageDown" => step(LINES as isize - 1),
                            "PageUp" => step(1 - LINES as isize),
                            "Home" => step(isize::MIN),
                            "End" => step(isize::MAX),
                            "Enter" | "Tab" => pick(at.get_untracked()),
                            "Escape" => grid.close_list(),
                            _ => {}
                        })
                        .child(values),
                ),
        )
}

// ----- The message -----------------------------------------------------------

/// The active cell's message.
pub fn cell_prompt(grid: Grid) -> impl IntoElement {
    dynamic(move || {
        grid.prompt
            .get()
            .map(|p| prompt_box(p).into_element())
            .into_iter()
            .collect::<Vec<_>>()
    })
}

fn prompt_box(p: Prompt) -> impl IntoElement {
    let mut lines = view()
        .absolute()
        .left(px(p.x as f32))
        .top(px(p.y as f32))
        .max_w(px(PROMPT_WIDTH as f32))
        .flex_col()
        .px_2()
        .py_1()
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().background)
        .text_color(move || theme().foreground)
        .shadow_md();
    if !p.title.is_empty() {
        lines = lines.child(text(p.title).text_sm().font_weight(FontWeight::SEMIBOLD));
    }
    if !p.text.is_empty() {
        lines = lines.child(text(p.text).text_sm());
    }
    lines
}
