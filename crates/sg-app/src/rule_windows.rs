//! The windows of conditional formatting (M8): one rule (the menu's short
//! windows and New/Edit Formatting Rule), and the rules manager. They edit
//! a copy ([`RuleDraft`], [`RuleList`]); [`crate::rules`] does the rest.

use nsh_base::theme;
use nsh_core::element::desktop::MenuItem;
use nsh_core::prelude::*;
use sg_calc::CondKind;
use sg_calc::cond::{AxisPlace, CellOp, PERIODS, TextOp};
use sg_calc::style::{Color, Dxf, Underline};

use crate::data::DataAction;
use crate::dialogs::{button, check, choice, column, field, radio, window_with};
use crate::editing::Input;
use crate::grid::{Grid, open_selected};
use crate::ribbon::icons;
use crate::ribbon::spec::{STANDARD_COLORS, THEME_COLORS};
use crate::rules::{
    AVERAGES, AXES, FORMATS, PointDraft, PointKind, RuleAction, RuleDraft, RuleList, What,
    bordered, named_format,
};

/// Sends `action` with the window closed (it opens another if need be).
fn send(grid: Grid, action: RuleAction) {
    grid.close_dialog_then(Input::Data(DataAction::Rules(action)));
}

fn label(t: &'static str) -> impl IntoElement {
    text(t).text_sm().whitespace_nowrap()
}

fn line() -> View {
    cells().flex_wrap()
}

/// A row of columns, which stays one when the window is narrow.
fn cells() -> View {
    view().flex_row().items_center().gap_2()
}

/// A menu of `names`, the one at `get` shown and checked.
fn names<const N: usize>(
    grid: Grid,
    width: f32,
    names: [&'static str; N],
    get: impl Fn() -> usize + Copy + 'static,
    set: impl Fn(usize) + Copy + 'static,
) -> View {
    let shown = move || SharedString::from(names.get(get()).copied().unwrap_or_default());
    choice(grid, width, shown, move || {
        let now = get();
        names
            .into_iter()
            .enumerate()
            .map(|(i, name)| {
                MenuItem::new(name)
                    .checked(i == now)
                    .on_select(move || set(i))
            })
            .collect()
    })
}

/// A menu of colors, `none` first when the color can be left out.
pub(crate) fn color_choice(
    grid: Grid,
    none: Option<&'static str>,
    get: impl Fn() -> Option<Color> + Copy + 'static,
    set: impl Fn(Option<Color>) + Copy + 'static,
) -> View {
    let rgb = move |c: Color| grid.model.with(|m| m.shown_color(c));
    let shown = move || {
        let name = match get() {
            None => none.unwrap_or_default().to_owned(),
            Some(c) => {
                let named = STANDARD_COLORS.iter().find(|(_, v)| Color::rgb(*v) == c);
                let theme = THEME_COLORS
                    .iter()
                    .find(|(_, index)| c == theme_color(*index));
                match (named.or(theme), rgb(c)) {
                    (Some((name, _)), _) => (*name).to_owned(),
                    (None, Some(rgb)) => format!("#{rgb:06X}"),
                    (None, None) => "Automatic".to_owned(),
                }
            }
        };
        SharedString::from(name)
    };
    let items = move || {
        let now = get();
        let item = move |name: &'static str, c: Color| {
            let item = MenuItem::new(name)
                .checked(now == Some(c))
                .on_select(move || set(Some(c)));
            match rgb(c) {
                Some(rgb) => item.icon(icons::swatch(rgb)),
                None => item,
            }
        };
        let mut items = Vec::new();
        if let Some(none) = none {
            items.push(
                MenuItem::new(none)
                    .checked(now.is_none())
                    .on_select(move || set(None)),
            );
            items.push(MenuItem::separator());
        }
        items.extend(THEME_COLORS.map(|(name, index)| item(name, theme_color(index))));
        items.push(MenuItem::separator());
        items.extend(STANDARD_COLORS.map(|(name, v)| item(name, Color::rgb(v))));
        items
    };
    cells()
        .gap_1()
        .child(
            view()
                .w(px(18.0))
                .h(px(18.0))
                .rounded(px(3.0))
                .border(px(1.0))
                .border_color(move || theme().border)
                .bg(move || match get().and_then(rgb) {
                    Some(rgb) => AdaptiveColor::rgb(rgb, rgb),
                    None => AdaptiveColor::TRANSPARENT,
                }),
        )
        .child(choice(grid, 140.0, shown, items))
}

fn theme_color(index: u32) -> Color {
    Color::Theme { index, tint: 0.0 }
}

/// What a format makes of text.
fn preview(grid: Grid, format: impl Fn() -> Option<Dxf> + Copy + 'static, width: f32) -> View {
    let rgb = move |c: Option<Color>| c.and_then(|c| grid.model.with(|m| m.shown_color(c)));
    let fill = move || rgb(format().and_then(|f| f.fill.flatten()));
    let edge = move || rgb(format().and_then(|f| f.border.and_then(|b| b.left.color)));
    let solid = |c: u32| AdaptiveColor::rgb(c, c);
    let shown = move || {
        let f = format().unwrap_or_default();
        let on = |b: Option<bool>| b == Some(true);
        let line = f.underline.is_some_and(|u| u != Underline::None);
        (on(f.bold), on(f.italic), line, on(f.strike))
    };
    column(width)
        .h(px(24.0))
        .items_center()
        .justify_center()
        .border(px(1.0))
        .border_color(move || edge().map_or(theme().border, solid))
        .bg(move || fill().map_or(AdaptiveColor::TRANSPARENT, solid))
        .child(dynamic(move || {
            let (bold, italic, underline, strike) = shown();
            let sample = if format().is_some() { "AaBbCcYyZz" } else { "" };
            let mut t = text(sample).text_sm().text_color(move || {
                let own = rgb(format().and_then(|f| f.font_color));
                // Automatic text stays dark on a fill.
                match (own, fill()) {
                    (Some(c), _) => solid(c),
                    (None, Some(_)) => solid(0),
                    (None, None) => theme().foreground,
                }
            });
            if bold {
                t = t.font_weight(FontWeight::BOLD);
            }
            if italic {
                t = t.italic();
            }
            if underline {
                t = t.underline();
            }
            if strike {
                t = t.line_through();
            }
            vec![t.into_element()]
        }))
}

/// A rule's window: the menu's short one, or New/Edit Formatting Rule.
pub fn rule_window(grid: Grid, start: RuleDraft) -> impl IntoElement {
    let title = start.title;
    let short = start.short;
    let what = signal(start.what);
    let first = stored(true);
    let spec = signal(start);
    let ok = move || {
        let mut draft = spec.get_untracked();
        draft.what = what.get_untracked();
        send(grid, RuleAction::Apply(Box::new(draft)));
    };
    let cancel = move || match spec.with_untracked(|s| s.list.clone()) {
        Some((list, _)) => send(grid, RuleAction::BackTo(Box::new(list))),
        None => grid.close_dialog(),
    };
    let fields = dynamic(move || {
        // The first field has the keyboard when the window opens.
        let focus = first.replace(false);
        vec![rule_fields(grid, spec, what.get(), focus).into_element()]
    });
    let mut body = view().flex_col().gap_3();
    match short {
        Some(sentence) => body = body.child(text(sentence).text_sm()),
        None => {
            let items = move || {
                let now = what.get_untracked();
                What::ALL
                    .into_iter()
                    .map(|w| {
                        MenuItem::new(w.label())
                            .checked(w == now)
                            .on_select(move || what.set(w))
                    })
                    .collect()
            };
            let shown = move || SharedString::from(what.get().label());
            body = body.child(
                line()
                    .child(label("Format cells by:"))
                    .child(choice(grid, 240.0, shown, items)),
            );
        }
    }
    body = body.child(view().flex_col().gap_2().child(fields));
    body = match short {
        Some(_) => body.child(named_formats(grid, spec)),
        None => body.child(dynamic(move || {
            let editor = what
                .get()
                .formats()
                .then(|| format_fields(grid, spec).into_element());
            editor.into_iter().collect::<Vec<_>>()
        })),
    };
    let width = if short.is_some() { 460.0 } else { 600.0 };
    let has_field = matches!(
        what.get_untracked(),
        What::Value | What::Text | What::Top | What::Formula
    );
    window_with(grid, title, width, !has_field, ok, cancel, body)
}

/// The short windows' choice of a format.
fn named_formats(grid: Grid, spec: Signal<RuleDraft>) -> impl IntoElement {
    let at = move || {
        let format = spec.with(|s| s.format.clone());
        (0..FORMATS.len())
            .find(|&i| named_format(i) == format)
            .unwrap_or(0)
    };
    line()
        .child(label("with"))
        .child(names(grid, 260.0, FORMATS, at, move |i| {
            spec.update(|s| s.format = named_format(i));
        }))
        .child(preview(
            grid,
            move || Some(spec.with(|s| s.format.clone())),
            110.0,
        ))
}

/// Fill, text color, border and the font's switches.
fn format_fields(grid: Grid, spec: Signal<RuleDraft>) -> impl IntoElement {
    let flip = move |name: &'static str, get: fn(&Dxf) -> bool, set: fn(&mut Dxf, bool)| {
        check(
            name,
            move || spec.with(|s| get(&s.format)),
            move || {
                spec.update(|s| {
                    let on = get(&s.format);
                    set(&mut s.format, !on);
                });
            },
        )
    };
    view()
        .flex_col()
        .gap_2()
        .child(
            line()
                .child(label("Fill:"))
                .child(color_choice(
                    grid,
                    Some("No Change"),
                    move || spec.with(|s| s.format.fill.flatten()),
                    move |c| spec.update(|s| s.format.fill = c.map(Some)),
                ))
                .child(label("Text:"))
                .child(color_choice(
                    grid,
                    Some("No Change"),
                    move || spec.with(|s| s.format.font_color),
                    move |c| spec.update(|s| s.format.font_color = c),
                )),
        )
        .child(
            line()
                .child(label("Border:"))
                .child(color_choice(
                    grid,
                    Some("No Change"),
                    move || {
                        let border = spec.with(|s| s.format.border.clone());
                        border.and_then(|b| b.left.color)
                    },
                    move |c| {
                        spec.update(|s| s.format = bordered(c, std::mem::take(&mut s.format)));
                    },
                ))
                .child(label("Preview:"))
                .child(preview(
                    grid,
                    move || Some(spec.with(|s| s.format.clone())),
                    140.0,
                )),
        )
        .child(
            line()
                .gap_4()
                .child(flip(
                    "Bold",
                    |f| f.bold == Some(true),
                    |f, on| f.bold = on.then_some(true),
                ))
                .child(flip(
                    "Italic",
                    |f| f.italic == Some(true),
                    |f, on| f.italic = on.then_some(true),
                ))
                .child(flip(
                    "Underline",
                    |f| f.underline.is_some_and(|u| u != Underline::None),
                    |f, on| f.underline = on.then_some(Underline::Single),
                ))
                .child(flip(
                    "Strikethrough",
                    |f| f.strike == Some(true),
                    |f, on| f.strike = on.then_some(true),
                )),
        )
}

/// A text box on one of the draft's texts; `focus`: it has the keyboard
/// when the window opens.
fn typed(
    spec: Signal<RuleDraft>,
    width: f32,
    focus: bool,
    get: fn(&RuleDraft) -> &String,
    set: fn(&mut RuleDraft) -> &mut String,
) -> impl IntoElement {
    let first = spec.with_untracked(|s| get(s).clone());
    let input = field(width)
        .value(move || spec.with(|s| get(s).clone()))
        .on_change(move |t: &str| spec.update(|s| t.clone_into(set(s))));
    if focus {
        open_selected(input, &first)
    } else {
        input
    }
}

/// What the rule compares with.
fn rule_fields(grid: Grid, spec: Signal<RuleDraft>, what: What, focus: bool) -> View {
    let short = spec.with_untracked(|s| s.short.is_some());
    let row = line();
    match what {
        What::Value => {
            let op = move || {
                let op = spec.with(|s| s.op);
                CellOp::ALL.iter().position(|o| *o == op).unwrap_or(0)
            };
            let ops = CellOp::ALL.map(CellOp::label);
            let row = if short {
                row
            } else {
                row.child(names(grid, 190.0, ops, op, move |i| {
                    spec.update(|s| s.op = CellOp::ALL[i]);
                }))
            };
            row.child(typed(spec, 140.0, focus, |s| &s.a, |s| &mut s.a))
                .child(dynamic(move || {
                    if spec.with(|s| s.op.two()) {
                        vec![
                            label("and").into_element(),
                            typed(spec, 140.0, false, |s| &s.b, |s| &mut s.b).into_element(),
                        ]
                    } else {
                        Vec::new()
                    }
                }))
        }
        What::Text => {
            let op = move || {
                let op = spec.with(|s| s.text_op);
                TextOp::ALL.iter().position(|o| *o == op).unwrap_or(0)
            };
            let ops = TextOp::ALL.map(TextOp::label);
            let row = if short {
                row
            } else {
                row.child(names(grid, 160.0, ops, op, move |i| {
                    spec.update(|s| s.text_op = TextOp::ALL[i]);
                }))
            };
            row.child(typed(spec, 260.0, focus, |s| &s.text, |s| &mut s.text))
        }
        What::Date => row.child(names(
            grid,
            200.0,
            PERIODS.map(|p| p.1),
            move || spec.with(|s| s.period),
            move |i| spec.update(|s| s.period = i),
        )),
        What::Top => {
            let row = if short {
                row
            } else {
                row.child(names(
                    grid,
                    110.0,
                    ["Top", "Bottom"],
                    move || usize::from(spec.with(|s| !s.top)),
                    move |i| spec.update(|s| s.top = i == 0),
                ))
            };
            let row = row.child(typed(spec, 70.0, focus, |s| &s.rank, |s| &mut s.rank));
            if short {
                let percent = spec.with_untracked(|s| s.percent);
                row.child(label(if percent { "%" } else { "" }))
            } else {
                row.child(check(
                    "% of the selected range",
                    move || spec.with(|s| s.percent),
                    move || spec.update(|s| s.percent = !s.percent),
                ))
            }
        }
        What::Average if short => row,
        What::Average => row
            .child(names(
                grid,
                170.0,
                AVERAGES.map(|a| a.0),
                move || spec.with(|s| s.average),
                move |i| spec.update(|s| s.average = i),
            ))
            .child(label("the average for the selected range")),
        What::Duplicate => row
            .child(names(
                grid,
                130.0,
                ["Duplicate", "Unique"],
                move || usize::from(spec.with(|s| s.unique)),
                move |i| spec.update(|s| s.unique = i == 1),
            ))
            .child(label("values")),
        What::Formula => view()
            .flex_col()
            .gap_1()
            .child(label("Format values where this formula is true:"))
            .child(typed(
                spec,
                540.0,
                focus,
                |s| &s.formula,
                |s| &mut s.formula,
            )),
        What::TwoColors | What::ThreeColors => {
            let mut points = vec![("Minimum", 0), ("Maximum", 2)];
            if what == What::ThreeColors {
                points.insert(1, ("Midpoint", 1));
            }
            let mut rows = view().flex_col().gap_2();
            for (name, i) in points {
                rows = rows.child(
                    line()
                        .child(view().w(px(80.0)).child(label(name)))
                        .child(point_fields(grid, spec, point_kinds(i), move |s| {
                            &mut s.points[i]
                        }))
                        .child(color_choice(
                            grid,
                            None,
                            move || Some(spec.with(|s| s.points[i].color)),
                            move |c| {
                                if let Some(c) = c {
                                    spec.update(|s| s.points[i].color = c);
                                }
                            },
                        )),
                );
            }
            rows
        }
        What::Bar => bar_fields(grid, spec),
        What::Blanks | What::NoBlanks | What::Errors | What::NoErrors => row,
    }
}

const ENDS: [PointKind; 5] = [
    PointKind::Lowest,
    PointKind::Number,
    PointKind::Percent,
    PointKind::Percentile,
    PointKind::Formula,
];

/// How a scale's lowest (0), middle (1) or highest (2) point can be given.
fn point_kinds(i: usize) -> Vec<PointKind> {
    let mut kinds = ENDS.to_vec();
    match i {
        0 => {}
        1 => {
            kinds.remove(0);
        }
        _ => kinds[0] = PointKind::Highest,
    }
    kinds
}

/// A point's kind and value.
fn point_fields(
    grid: Grid,
    spec: Signal<RuleDraft>,
    kinds: Vec<PointKind>,
    at: impl Fn(&mut RuleDraft) -> &mut PointDraft + Copy + 'static,
) -> View {
    let get = move || {
        // The places are the same for reading and writing.
        let mut s = spec.get();
        at(&mut s).clone()
    };
    let items = move || {
        let now = get().kind;
        kinds
            .iter()
            .map(|&k| {
                MenuItem::new(k.label())
                    .checked(k == now)
                    .on_select(move || spec.update(|s| at(s).kind = k))
            })
            .collect()
    };
    let takes = move || get().kind.takes_value();
    line()
        .child(choice(
            grid,
            130.0,
            move || SharedString::from(get().kind.label()),
            items,
        ))
        .child(view().w(px(96.0)).child(when(takes, move || {
            field(96.0)
                .value(move || get().value)
                .on_change(move |t: &str| spec.update(|s| t.clone_into(&mut at(s).value)))
        })))
}

fn bar_fields(grid: Grid, spec: Signal<RuleDraft>) -> View {
    let ends = |i: usize| {
        let mut kinds = point_kinds(i * 2);
        kinds.insert(0, PointKind::Automatic);
        kinds
    };
    let end = move |name: &'static str, i: usize| {
        line()
            .child(view().w(px(80.0)).child(label(name)))
            .child(point_fields(grid, spec, ends(i), move |s| &mut s.ends[i]))
    };
    view()
        .flex_col()
        .gap_2()
        .child(end("Minimum", 0))
        .child(end("Maximum", 1))
        .child(
            line()
                .child(view().w(px(80.0)).child(label("Color")))
                .child(color_choice(
                    grid,
                    None,
                    move || Some(spec.with(|s| s.bar.color)),
                    move |c| {
                        if let Some(c) = c {
                            spec.update(|s| {
                                // Its border was the same color.
                                if s.bar.border == Some(s.bar.color) {
                                    s.bar.border = Some(c);
                                }
                                s.bar.color = c;
                            });
                        }
                    },
                ))
                .child(radio(
                    "Gradient Fill",
                    move || spec.with(|s| s.bar.gradient),
                    move || spec.update(|s| s.bar.gradient = true),
                ))
                .child(radio(
                    "Solid Fill",
                    move || spec.with(|s| !s.bar.gradient),
                    move || spec.update(|s| s.bar.gradient = false),
                )),
        )
        .child(
            line()
                .child(view().w(px(80.0)).child(label("Border")))
                .child(color_choice(
                    grid,
                    Some("No Border"),
                    move || spec.with(|s| s.bar.border),
                    move |c| spec.update(|s| s.bar.border = c),
                ))
                .child(label("Negative"))
                .child(color_choice(
                    grid,
                    Some("Same Color"),
                    move || spec.with(|s| s.bar.negative),
                    move |c| spec.update(|s| s.bar.negative = c),
                )),
        )
        .child(
            line()
                .child(view().w(px(80.0)).child(label("Axis")))
                .child(names(
                    grid,
                    130.0,
                    AXES.map(|a| a.0),
                    move || {
                        let now: AxisPlace = spec.with(|s| s.bar.axis);
                        AXES.iter().position(|a| a.1 == now).unwrap_or(0)
                    },
                    move |i| spec.update(|s| s.bar.axis = AXES[i].1),
                ))
                .child(label("Direction"))
                .child(names(
                    grid,
                    130.0,
                    ["Left-to-Right", "Right-to-Left"],
                    move || usize::from(spec.with(|s| s.bar.right_to_left)),
                    move |i| spec.update(|s| s.bar.right_to_left = i == 1),
                )),
        )
        .child(check(
            "Show Bar Only",
            move || spec.with(|s| !s.bar.show_value),
            move || spec.update(|s| s.bar.show_value = !s.bar.show_value),
        ))
}

/// Conditional Formatting Rules Manager.
pub fn rules_window(grid: Grid, start: RuleList) -> impl IntoElement {
    let list = signal(start);
    // The rows are drawn again when one comes, goes or moves; typing in one
    // doesn't.
    let shape = signal(0_u32);
    let redraw = move || shape.update(|s| *s = s.wrapping_add(1));
    let now = move || Box::new(list.get_untracked());
    let ok = move || send(grid, RuleAction::ApplyList(now()));
    let rows = dynamic(move || {
        shape.get();
        let l = list.get_untracked();
        let shown = l.shown();
        if shown.is_empty() {
            return vec![text("No rules here.").text_sm().into_element()];
        }
        shown
            .into_iter()
            .map(|i| rule_row(grid, list, &l, i).into_element())
            .collect::<Vec<_>>()
    });
    let body = view()
        .flex_col()
        .gap_3()
        .child(
            line()
                .child(label("Show formatting rules for:"))
                .child(names(
                    grid,
                    170.0,
                    ["Current Selection", "This Worksheet"],
                    move || usize::from(list.with(|l| l.whole_sheet)),
                    move |i| {
                        list.update(|l| {
                            l.whole_sheet = i == 1;
                            let shown = l.shown();
                            if !shown.contains(&l.at) {
                                l.at = shown.first().copied().unwrap_or(0);
                            }
                        });
                        redraw();
                    },
                )),
        )
        .child(
            line()
                .child(button("New Rule...", move || {
                    send(grid, RuleAction::NewIn(now()));
                }))
                .child(button("Edit Rule...", move || {
                    send(grid, RuleAction::EditIn(now()));
                }))
                .child(button("Delete Rule", move || {
                    list.update(RuleList::delete);
                    redraw();
                }))
                .child(button("Move Up", move || {
                    list.update(|l| l.shift(true));
                    redraw();
                }))
                .child(button("Move Down", move || {
                    list.update(|l| l.shift(false));
                    redraw();
                })),
        )
        .child(
            cells()
                .child(
                    column(240.0)
                        .pl(px(6.0))
                        .child(text("Rule (applied in order shown)").text_xs()),
                )
                .child(column(110.0).child(text("Format").text_xs()))
                .child(column(200.0).child(text("Applies to").text_xs()))
                .child(text("Stop If True").text_xs().whitespace_nowrap()),
        )
        .child(
            scroll()
                .h(px(220.0))
                .child(view().flex_col().gap_1().child(rows)),
        );
    window_with(
        grid,
        "Conditional Formatting Rules Manager",
        680.0,
        true,
        ok,
        move || grid.close_dialog(),
        body,
    )
}

fn rule_row(grid: Grid, list: Signal<RuleList>, l: &RuleList, i: usize) -> impl IntoElement {
    let row = &l.rows[i];
    let title = row.rule.kind().title();
    let strip: Vec<Color> = match row.rule.kind() {
        CondKind::Scale(stops) => stops.iter().map(|s| s.1).collect(),
        CondKind::Bar(bar) => vec![bar.color],
        _ => Vec::new(),
    };
    let format = row.format.clone();
    let select = move || list.update(|l| l.at = i);
    let format = stored(format);
    cells()
        .h(px(34.0))
        .rounded(px(4.0))
        .bg(move || {
            if list.with(|l| l.at == i) {
                theme().accent
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .label(title.clone())
        .on_press(select)
        .child(
            column(240.0)
                .pl(px(6.0))
                .child(text(title).text_sm().whitespace_nowrap()),
        )
        .child(if strip.is_empty() {
            preview(grid, move || format.with(|f| f.clone()), 110.0)
        } else {
            // A scale's colors, lowest first, or a bar's.
            let mut colors = column(110.0)
                .flex_row()
                .h(px(24.0))
                .border(px(1.0))
                .border_color(move || theme().border);
            for c in strip {
                let c = grid.model.with(|m| m.shown_color(c)).unwrap_or(0);
                colors = colors.child(view().flex_1().bg(AdaptiveColor::rgb(c, c)));
            }
            colors
        })
        .child(
            field(200.0)
                .value(move || {
                    list.with(|l| l.rows.get(i).map(|r| r.applies.clone()).unwrap_or_default())
                })
                .on_change(move |t: &str| {
                    list.update(|l| {
                        l.at = i;
                        if let Some(r) = l.rows.get_mut(i) {
                            t.clone_into(&mut r.applies);
                        }
                    });
                }),
        )
        .child(
            check(
                "",
                move || list.with(|l| l.rows.get(i).is_some_and(|r| r.stop)),
                move || {
                    list.update(|l| {
                        l.at = i;
                        if let Some(r) = l.rows.get_mut(i) {
                            r.stop = !r.stop;
                        }
                    });
                },
            )
            .label("Stop If True"),
        )
}
