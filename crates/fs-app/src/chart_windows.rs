//! The Edit Chart window (M10): a chart's titles and legend, and its data
//! (Excel's Select Data). What it holds and does is [`crate::chart_edit`].

use fs_calc::chart::Side;
use nsh_base::theme;
use nsh_core::element::desktop::MenuItem;
use nsh_core::prelude::*;

use crate::chart_edit::{ChartAction, ChartDraft, ChartPage, SeriesDraft, TitleDraft};
use crate::dialogs::{button, check, choice, field, window};
use crate::editing::Input;
use crate::grid::{Grid, open_selected};
use crate::ribbon::view::hover;

const PAGES: [(&str, ChartPage); 2] = [
    ("Titles and Legend", ChartPage::Titles),
    ("Data", ChartPage::Data),
];

/// Where a legend goes, as Excel lists it.
const LEGENDS: [(&str, Option<Side>); 6] = [
    ("None", None),
    ("Right", Some(Side::Right)),
    ("Top", Some(Side::Top)),
    ("Left", Some(Side::Left)),
    ("Bottom", Some(Side::Bottom)),
    ("Top Right", Some(Side::TopRight)),
];

fn label(t: &'static str) -> impl IntoElement {
    text(t).text_sm().whitespace_nowrap()
}

fn row(name: &'static str) -> View {
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .child(view().w(px(110.0)).child(label(name)))
}

fn note(t: &'static str) -> impl IntoElement {
    text(t)
        .text_xs()
        .text_color(move || theme().muted_foreground)
}

pub fn chart_window(grid: Grid, start: ChartDraft) -> impl IntoElement {
    let page = signal(start.page);
    let draft = signal(start);
    let first = stored(true);
    let ok = move || {
        let mut draft = Box::new(draft.get_untracked());
        draft.page = page.get_untracked();
        grid.close_dialog_then(Input::Chart(ChartAction::Apply(draft)));
    };
    let mut tabs = view().flex_row().gap_1();
    for (name, which) in PAGES {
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
    let shown = dynamic(move || {
        let opening = first.replace(false);
        vec![match page.get() {
            ChartPage::Titles => titles_page(grid, draft, opening).into_element(),
            ChartPage::Data => data_page(draft, opening).into_element(),
        }]
    });
    let body = view()
        .flex_col()
        .gap_3()
        .child(tabs)
        .child(view().flex_col().h(px(300.0)).child(shown));
    window(grid, "Edit Chart", 560.0, false, ok, body)
}

/// A title's box to tick and its text. Typing shows it.
fn title_line(
    draft: Signal<ChartDraft>,
    name: &'static str,
    opening: bool,
    get: impl Fn(&ChartDraft) -> Option<&TitleDraft> + Copy + 'static,
    change: impl Fn(&mut ChartDraft, &dyn Fn(&mut TitleDraft)) + Copy + 'static,
) -> View {
    let text_now = move |d: &ChartDraft| get(d).map(|t| t.text.clone()).unwrap_or_default();
    let start = draft.with_untracked(text_now);
    let input = field(330.0)
        .value(move || draft.with(text_now))
        .on_change(move |t: &str| {
            draft.update(|d| {
                change(d, &|title| {
                    if title.text != t {
                        t.clone_into(&mut title.text);
                        title.on = true;
                    }
                });
            });
        });
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .child(view().w(px(180.0)).child(check(
            name,
            move || draft.with(|d| get(d).is_some_and(|t| t.on)),
            move || draft.update(|d| change(d, &|title| title.on = !title.on)),
        )))
        .child(if opening {
            open_selected(input, &start)
        } else {
            input
        })
}

fn titles_page(grid: Grid, draft: Signal<ChartDraft>, opening: bool) -> View {
    let mut page = view().flex_col().gap_2().child(title_line(
        draft,
        "Chart title",
        opening,
        |d| Some(&d.title),
        |d, f| f(&mut d.title),
    ));
    let axes: Vec<&'static str> =
        draft.with_untracked(|d| d.axes.iter().map(|a| a.label).collect());
    for (i, name) in axes.into_iter().enumerate() {
        page = page.child(title_line(
            draft,
            name,
            false,
            move |d| d.axes.get(i).map(|a| &a.title),
            move |d, f| {
                if let Some(a) = d.axes.get_mut(i) {
                    f(&mut a.title);
                }
            },
        ));
    }
    let side = move || {
        let now = draft.with(|d| d.legend);
        let named = LEGENDS.iter().find(|(_, s)| *s == now);
        SharedString::from(named.map_or("", |(name, _)| *name))
    };
    let sides = move || {
        let now = draft.with_untracked(|d| d.legend);
        LEGENDS
            .into_iter()
            .map(|(name, s)| {
                MenuItem::new(name)
                    .checked(s == now)
                    .on_select(move || draft.update(|d| d.legend = s))
            })
            .collect()
    };
    page.child(
        view()
            .flex_row()
            .items_center()
            .gap_2()
            .child(view().w(px(180.0)).child(label("Legend")))
            .child(choice(grid, 130.0, side, sides)),
    )
    .child(note(
        "Type a text, or = and a cell to take it from there: =Sheet1!$A$1",
    ))
}

/// A field of the selected series.
fn series_field(
    draft: Signal<ChartDraft>,
    get: fn(&SeriesDraft) -> &String,
    set: fn(&mut SeriesDraft) -> &mut String,
) -> nsh_core::element::Input {
    field(400.0)
        .value(move || draft.with(|d| d.picked().map(|s| get(s).clone()).unwrap_or_default()))
        .on_change(move |t: &str| {
            draft.update(|d| {
                let at = d.at;
                if let Some(s) = d.series.get_mut(at) {
                    t.clone_into(set(s));
                }
            });
        })
}

fn data_page(draft: Signal<ChartDraft>, opening: bool) -> View {
    let count = computed(move || draft.with(|d| d.series.len()));
    let rows = dynamic(move || {
        let count = count.get();
        if count == 0 {
            return vec![
                text("No series. Press Add for the first one.")
                    .text_sm()
                    .into_element(),
            ];
        }
        (0..count)
            .map(|i| series_row(draft, i).into_element())
            .collect::<Vec<_>>()
    });
    let scatter = draft.with_untracked(|d| d.scatter);
    let start = draft
        .with_untracked(|d| d.picked().map(|s| s.name.clone()))
        .unwrap_or_default();
    let name = series_field(draft, |s| &s.name, |s| &mut s.name);
    let name = if opening {
        open_selected(name, &start)
    } else {
        name
    };
    let vals = series_field(draft, |s| &s.vals, |s| &mut s.vals);
    let mut fields = view()
        .flex_col()
        .gap_2()
        .child(row("Series name:").child(name));
    if scatter {
        let x = series_field(draft, |s| &s.cats, |s| &mut s.cats);
        fields = fields
            .child(row("X values:").child(x))
            .child(row("Y values:").child(vals));
    } else {
        let cats = field(400.0)
            .value(move || draft.with(|d| d.cats.clone()))
            .on_change(move |t: &str| draft.update(|d| t.clone_into(&mut d.cats)));
        fields = fields
            .child(row("Values:").child(vals))
            .child(row("Categories (all):").child(cats));
    }
    view()
        .flex_col()
        .gap_2()
        .child(
            view()
                .flex_row()
                .gap_2()
                .child(button("Add", move || draft.update(ChartDraft::add)))
                .child(button("Remove", move || draft.update(ChartDraft::remove)))
                .child(button("Move Up", move || draft.update(|d| d.shift(true))))
                .child(button("Move Down", move || {
                    draft.update(|d| d.shift(false))
                })),
        )
        .child(
            scroll()
                .h(px(130.0))
                .border(px(1.0))
                .border_color(move || theme().border)
                .child(view().flex_col().child(rows)),
        )
        .child(fields)
        .child(note(
            "Type = and the cells: =Sheet1!$B$2:$B$7. A name can be a text too.",
        ))
}

fn series_row(draft: Signal<ChartDraft>, i: usize) -> impl IntoElement {
    let name = move || {
        let name = draft.with(|d| d.series.get(i).map(|s| s.label(i)));
        SharedString::from(name.unwrap_or_default())
    };
    let vals = move || {
        let vals = draft.with(|d| d.series.get(i).map(|s| s.vals.clone()));
        SharedString::from(vals.unwrap_or_default())
    };
    let cell = |width: f32, shown: AnyElement| {
        view()
            .w(px(width))
            .pl(px(6.0))
            .overflow_hidden()
            .child(shown)
    };
    view()
        .flex_row()
        .items_center()
        .h(px(24.0))
        .bg(move || {
            if draft.with(|d| d.at == i) {
                theme().accent
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .on_press(move || draft.update(|d| d.at = i))
        .child(cell(
            230.0,
            text(name).text_sm().whitespace_nowrap().into_element(),
        ))
        .child(cell(
            270.0,
            text(vals).text_sm().whitespace_nowrap().into_element(),
        ))
}
