//! The Page Setup window: Page, Margins, Header/Footer and Sheet, as
//! Excel's. What it holds and checks is [`crate::printing::setup`]'s work.

use fs_calc::page::{PAPERS, PrintErrors, paper};
use nsh_core::element::desktop::MenuItem;
use nsh_core::prelude::*;

use crate::dialogs::{check, choice, field, page_tabs, radio, window};
use crate::editing::Input;
use crate::grid::Grid;
use crate::printing::heads::{FIELDS, PRESETS, split};
use crate::printing::setup::{HeadKind, PageAction, PageDraft, Part};

const PARTS: [(&str, Part); 4] = [
    ("Page", Part::Page),
    ("Margins", Part::Margins),
    ("Header/Footer", Part::HeadFoot),
    ("Sheet", Part::Sheet),
];

type Draft = Signal<PageDraft>;

fn label(t: &'static str) -> impl IntoElement {
    text(t).text_sm().whitespace_nowrap()
}

fn row() -> View {
    view().flex_row().flex_wrap().items_center().gap_2()
}

fn named(name: &'static str) -> View {
    row().child(view().w(px(130.0)).child(label(name)))
}

fn column() -> View {
    view().flex_col().gap_2()
}

/// A text box on one of the draft's texts; `set` runs when it is typed in.
fn typed(
    draft: Draft,
    width: f32,
    get: impl Fn(&PageDraft) -> &String + Copy + 'static,
    set: impl Fn(&mut PageDraft) -> &mut String + Copy + 'static,
) -> nsh_core::element::Input {
    field(width)
        .value(move || draft.with(|d| get(d).clone()))
        .on_change(move |t: &str| {
            if draft.with_untracked(|d| get(d) != t) {
                draft.update(|d| t.clone_into(set(d)));
            }
        })
}

fn flag(
    draft: Draft,
    name: &'static str,
    get: fn(&PageDraft) -> bool,
    set: fn(&mut PageDraft, bool),
) -> View {
    check(
        name,
        move || draft.with(get),
        move || {
            draft.update(|d| {
                let on = get(d);
                set(d, !on);
            });
        },
    )
}

/// The Page Setup window.
pub fn page_window(grid: Grid, start: PageDraft) -> impl IntoElement {
    let part = signal(start.part);
    let draft = signal(start);
    let kind = signal(HeadKind::Usual);
    let ok = move || {
        let draft = draft.get_untracked();
        // A mistake says so and leaves the window open.
        if let Err(why) = draft.finish() {
            return grid.update(|m| m.refuse(&why));
        }
        grid.close_dialog_then(Input::Page(PageAction::Apply(Box::new(draft))));
    };
    let shown = dynamic(move || {
        vec![match part.get() {
            Part::Page => page_part(grid, draft).into_element(),
            Part::Margins => margins_part(draft).into_element(),
            Part::HeadFoot => heads_part(grid, draft, kind).into_element(),
            Part::Sheet => sheet_part(grid, draft).into_element(),
        }]
    });
    let body = view()
        .flex_col()
        .gap_3()
        .child(page_tabs(part, &PARTS))
        .child(view().flex_col().min_h(px(270.0)).child(shown));
    window(grid, "Page Setup", 560.0, true, ok, body)
}

fn page_part(grid: Grid, draft: Draft) -> View {
    let way = move |name, on: bool| {
        radio(
            name,
            move || draft.with(|d| d.setup.landscape == on),
            move || draft.update(|d| d.setup.landscape = on),
        )
    };
    let papers = move || {
        let now = draft.with_untracked(|d| paper(d.setup.paper).id);
        PAPERS
            .iter()
            .map(|p| {
                let id = p.id;
                MenuItem::new(p.name)
                    .checked(id == now)
                    .on_select(move || draft.update(|d| d.setup.paper = id))
            })
            .collect()
    };
    let paper_name = move || SharedString::from(draft.with(|d| paper(d.setup.paper).name));
    let fits = move |on: bool| draft.update(|d| d.setup.fit = on);
    column()
        .gap_3()
        .child(
            named("Orientation")
                .child(way("Portrait", false))
                .child(way("Landscape", true)),
        )
        .child(
            named("Scaling")
                .child(radio(
                    "Adjust to",
                    move || draft.with(|d| !d.setup.fit),
                    move || fits(false),
                ))
                .child(typed(
                    draft,
                    60.0,
                    |d| &d.scale,
                    |d| {
                        d.setup.fit = false;
                        &mut d.scale
                    },
                ))
                .child(label("% normal size")),
        )
        .child(
            named("")
                .child(radio(
                    "Fit to",
                    move || draft.with(|d| d.setup.fit),
                    move || fits(true),
                ))
                .child(typed(
                    draft,
                    50.0,
                    |d| &d.wide,
                    |d| {
                        d.setup.fit = true;
                        &mut d.wide
                    },
                ))
                .child(label("page(s) wide by"))
                .child(typed(
                    draft,
                    50.0,
                    |d| &d.tall,
                    |d| {
                        d.setup.fit = true;
                        &mut d.tall
                    },
                ))
                .child(label("tall")),
        )
        .child(named("Paper size").child(choice(grid, 200.0, paper_name, papers)))
        .child(named("First page number").child(typed(
            draft,
            80.0,
            |d| &d.first_page,
            |d| &mut d.first_page,
        )))
}

fn margins_part(draft: Draft) -> View {
    let side = move |name: &'static str, i: usize| {
        view().flex_col().gap_1().child(label(name)).child(typed(
            draft,
            80.0,
            move |d| &d.margins[i],
            move |d| &mut d.margins[i],
        ))
    };
    column()
        .gap_3()
        .child(label("In inches:"))
        .child(row().gap_6().child(side("Top", 2)).child(side("Header", 4)))
        .child(row().gap_6().child(side("Left", 0)).child(side("Right", 1)))
        .child(
            row()
                .gap_6()
                .child(side("Bottom", 3))
                .child(side("Footer", 5)),
        )
        .child(label("Center on page"))
        .child(
            row()
                .gap_6()
                .child(flag(
                    draft,
                    "Horizontally",
                    |d| d.setup.center_across,
                    |d, on| d.setup.center_across = on,
                ))
                .child(flag(
                    draft,
                    "Vertically",
                    |d| d.setup.center_down,
                    |d, on| d.setup.center_down = on,
                )),
        )
}

fn heads_part(grid: Grid, draft: Draft, kind: Signal<HeadKind>) -> View {
    // The text box last typed in: what "Insert" adds to.
    let last = signal((0_usize, 1_usize));
    let one = move |foot: usize| {
        let presets = move || {
            PRESETS
                .iter()
                .map(|(name, code)| {
                    MenuItem::new(*name).on_select(move || {
                        let k = kind.get_untracked() as usize;
                        draft.update(|d| d.heads[k][foot] = split(code));
                    })
                })
                .collect()
        };
        let name = if foot == 0 { "Header" } else { "Footer" };
        let mut boxes = row();
        for (i, place) in ["Left", "Center", "Right"].into_iter().enumerate() {
            let at = element_ref();
            at.on_focus_in(move || last.set((foot, i)));
            at.on_focus_out(|| {});
            boxes = boxes.child(
                view()
                    .flex_col()
                    .gap_1()
                    .flex_1()
                    .min_w(px(100.0))
                    .child(label(place))
                    .child(
                        field(160.0)
                            .element_ref(&at)
                            .select_text_on_focus(false)
                            .value(move || {
                                draft.with(|d| d.heads[kind.get() as usize][foot][i].clone())
                            })
                            .on_change(move |t: &str| {
                                let k = kind.get_untracked() as usize;
                                if draft.with_untracked(|d| d.heads[k][foot][i] != t) {
                                    draft.update(|d| t.clone_into(&mut d.heads[k][foot][i]));
                                }
                            }),
                    ),
            );
        }
        column()
            .child(named(name).child(choice(
                grid,
                200.0,
                move || SharedString::from("Ready-made"),
                presets,
            )))
            .child(boxes)
    };
    let insert = move || {
        FIELDS
            .iter()
            .map(|&(name, shown, _)| {
                MenuItem::new(name).on_select(move || {
                    let (foot, i) = last.get_untracked();
                    let k = kind.get_untracked() as usize;
                    draft.update(|d| d.heads[k][foot][i].push_str(shown));
                })
            })
            .collect()
    };
    let into = move || {
        let (foot, i) = last.get();
        let names = [["header", "footer"][foot], ["left", "center", "right"][i]];
        SharedString::from(format!("Add to the {} {}", names[1], names[0]))
    };
    let kinds = dynamic(move || {
        let (even, first) = draft.with(|d| (d.own_even, d.own_first));
        if !even && !first {
            if kind.get_untracked() != HeadKind::Usual {
                kind.set(HeadKind::Usual);
            }
            return Vec::new();
        }
        let mut pages = vec![(
            if even { "Odd pages" } else { "Other pages" },
            HeadKind::Usual,
        )];
        if even {
            pages.push(("Even pages", HeadKind::Even));
        }
        if first {
            pages.push(("First page", HeadKind::First));
        }
        if !pages.iter().any(|p| p.1 == kind.get_untracked()) {
            kind.set(HeadKind::Usual);
        }
        vec![page_tabs(kind, &pages).into_element()]
    });
    column()
        .gap_3()
        .child(kinds)
        .child(one(0))
        .child(one(1))
        .child(row().child(choice(grid, 240.0, into, insert)))
        .child(
            row()
                .gap_4()
                .child(flag(
                    draft,
                    "Different odd and even pages",
                    |d| d.own_even,
                    |d, on| d.own_even = on,
                ))
                .child(flag(
                    draft,
                    "Different first page",
                    |d| d.own_first,
                    |d, on| d.own_first = on,
                )),
        )
        .child(
            row()
                .gap_4()
                .child(flag(
                    draft,
                    "Scale with document",
                    |d| !d.setup.head_foot.fixed_size,
                    |d, on| d.setup.head_foot.fixed_size = !on,
                ))
                .child(flag(
                    draft,
                    "Align with page margins",
                    |d| !d.setup.head_foot.own_sides,
                    |d, on| d.setup.head_foot.own_sides = !on,
                )),
        )
}

fn sheet_part(grid: Grid, draft: Draft) -> View {
    let errors = move || {
        let now = draft.with_untracked(|d| d.setup.errors);
        PrintErrors::ALL
            .into_iter()
            .map(|e| {
                MenuItem::new(e.label())
                    .checked(e == now)
                    .on_select(move || draft.update(|d| d.setup.errors = e))
            })
            .collect()
    };
    let order = move |name, across: bool| {
        radio(
            name,
            move || draft.with(|d| d.setup.across_first == across),
            move || draft.update(|d| d.setup.across_first = across),
        )
    };
    column()
        .gap_3()
        .child(named("Print area").child(typed(draft, 300.0, |d| &d.area, |d| &mut d.area)))
        .child(
            named("Rows to repeat")
                .child(typed(
                    draft,
                    120.0,
                    |d| &d.title_rows,
                    |d| &mut d.title_rows,
                ))
                .child(label("at the top, as $1:$2")),
        )
        .child(
            named("Columns to repeat")
                .child(typed(
                    draft,
                    120.0,
                    |d| &d.title_cols,
                    |d| &mut d.title_cols,
                ))
                .child(label("at the left, as $A:$B")),
        )
        .child(
            named("Print")
                .gap_4()
                .child(flag(
                    draft,
                    "Gridlines",
                    |d| d.setup.gridlines,
                    |d, on| d.setup.gridlines = on,
                ))
                .child(flag(
                    draft,
                    "Row and column headings",
                    |d| d.setup.headings,
                    |d, on| d.setup.headings = on,
                ))
                .child(flag(
                    draft,
                    "Black and white",
                    |d| d.setup.black_and_white,
                    |d, on| d.setup.black_and_white = on,
                )),
        )
        .child(named("Cell errors as").child(choice(
            grid,
            140.0,
            move || SharedString::from(draft.with(|d| d.setup.errors.label())),
            errors,
        )))
        .child(
            named("Page order")
                .child(order("Down, then over", false))
                .child(order("Over, then down", true)),
        )
}
