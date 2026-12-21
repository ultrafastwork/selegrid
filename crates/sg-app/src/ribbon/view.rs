//! Draws the ribbon: the title bar with the Quick Access Toolbar, the
//! tabs, the active tab's groups, what folded groups and ⋯ open, the key
//! tips, and the strip that asks for a value.

use nsh_base::{theme, title_bar, tooltip};
use nsh_core::element::{ImageSrc, input, overlay, svg};
use nsh_core::prelude::*;

use crate::colors;
use crate::ribbon::icons::{self, Icon};
use crate::ribbon::keys::Level;
use crate::ribbon::layout::{ARROW, BUTTON, GROUP_PAD, GroupSlot, Layout, Slot, control_width};
use crate::ribbon::spec::{
    Cmd, Control, FILE_KEYS, Kind, Menu, OVERFLOW_KEYS, Prompt, QUICK, TabId,
};
use crate::ribbon::{Flyout, Ribbon};

/// The title bar with the Quick Access Toolbar.
pub const TITLE_HEIGHT: f32 = 34.0;
/// The tab names.
const TABS_HEIGHT: f32 = 30.0;
/// Above the buttons.
const ROW_TOP: f32 = 3.0;
/// The row of buttons, with the space above and under it.
const ROW_HEIGHT: f32 = ROW_TOP + BUTTON + 1.0;
/// The group names under it.
const NAMES_HEIGHT: f32 = 15.0;
/// Under the group names, before the ribbon's lower edge.
const NAMES_GAP: f32 = 4.0;
/// Where the row of buttons ends in the window: menus open here.
pub const ROW_BOTTOM: f32 = TITLE_HEIGHT + TABS_HEIGHT + ROW_HEIGHT;

/// An icon's side: Fluent's drawings are made for 20 pixels.
const ICON: f32 = 20.0;

/// Text in the ribbon.
const TEXT: f32 = 12.0;

/// The app's green, for the active tab.
fn green() -> AdaptiveColor {
    colors::GREEN.into()
}

/// Behind a button under the pointer.
pub fn hover() -> AdaptiveColor {
    colors::HOVER.into()
}

/// Behind a button that is on.
fn pressed() -> AdaptiveColor {
    colors::PRESSED.into()
}

pub fn source(icon: Icon) -> ImageSrc {
    ImageSrc::svg_markup(&icons::markup(icon))
}

/// An icon, `size` points wide, in the text's color.
pub fn glyph(icon: Icon, size: f32) -> impl IntoElement {
    sized(source(icon), size)
}

pub fn sized(src: impl IntoReactive<ImageSrc>, size: f32) -> impl IntoElement {
    svg(src).w(px(size)).h(px(size))
}

/// A key tip.
pub fn badge(keys: impl Into<SharedString>) -> View {
    view()
        .px(px(4.0))
        .h(px(16.0))
        .items_center()
        .justify_center()
        .rounded(px(3.0))
        .bg(AdaptiveColor::from(colors::BADGE))
        .child(
            text(keys.into())
                .text_size(px(11.0))
                .whitespace_nowrap()
                .text_color(AdaptiveColor::from(colors::BADGE_TEXT)),
        )
}

/// The badge of `keys` while key tips are on `level`, at the bottom of
/// the button around it.
fn tip(ribbon: Ribbon, level: Level, keys: &'static str) -> impl IntoElement {
    when(
        move || {
            !ribbon.file_page.get()
                && ribbon
                    .tips
                    .with(|t| t.as_ref().is_some_and(|t| t.shows(level, keys)))
        },
        move || {
            view()
                .absolute()
                .left(px(-10.0))
                .right(px(-10.0))
                .bottom(px(-7.0))
                .flex_row()
                .justify_center()
                .child(badge(keys))
        },
    )
}

/// The hint a button shows under the resting pointer.
fn hint(name: &'static str, shortcut: &'static str, more: &'static str) -> impl IntoTooltip {
    let title = if shortcut.is_empty() {
        name.to_owned()
    } else {
        format!("{name} ({shortcut})")
    };
    let mut body = view()
        .flex_col()
        .gap_1()
        .max_w(px(260.0))
        .px_2()
        .py_1()
        .rounded(px(4.0))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().popover)
        .text_color(move || theme().popover_foreground)
        .child(
            text(title)
                .text_size(px(TEXT))
                .font_weight(FontWeight::SEMIBOLD),
        );
    if !more.is_empty() {
        body = body.child(text(more).text_size(px(TEXT)));
    }
    tooltip().placement(Placement::Bottom).child(body)
}

/// Where the element pressed starts in the window, and `height` under it.
fn below(e: &PressEvent, dx: f32, height: f32) -> Point<Points> {
    Point {
        x: Points(e.page_position.x.0 - e.position.x.0 - dx),
        y: Points(e.page_position.y.0 - e.position.y.0 + height),
    }
}

// ----- Buttons ---------------------------------------------------------------

/// A control's icon, following the last color or border for those buttons.
fn control_icon(ribbon: Ribbon, control: &'static Control) -> impl IntoElement {
    let icon = control.icon;
    let menu = control.menu();
    sized(
        move || match menu {
            Some(Menu::Fill) => {
                ImageSrc::svg_markup(&icons::with_color_bar(icon, ribbon.fill.get().1))
            }
            Some(Menu::FontColor) => {
                ImageSrc::svg_markup(&icons::with_color_bar(icon, ribbon.font_color.get().1))
            }
            Some(Menu::Borders) => ImageSrc::svg_markup(&icons::borders(ribbon.borders.get())),
            _ => source(icon),
        },
        ICON,
    )
}

fn chevron() -> impl IntoElement {
    glyph(Icon::Opens, 10.0)
}

/// A control with its icon, label and ▾, `width` wide.
fn control_view(
    ribbon: Ribbon,
    level: Level,
    control: &'static Control,
    width: f32,
    label: bool,
) -> impl IntoElement {
    let works = move || control.while_editing || !ribbon.state(|s| s.editing);
    let on = move || control.on.is_some_and(|on| ribbon.state(on));
    let background = move || {
        if on() {
            pressed()
        } else {
            AdaptiveColor::TRANSPARENT
        }
    };
    let part = move || {
        view()
            .label(control.label)
            .flex_row()
            .items_center()
            .h(px(BUTTON))
            .hover(|s| s.bg(hover()))
    };
    let shell = view()
        .relative()
        .flex_row()
        .flex_none()
        .w(px(width))
        .h(px(BUTTON))
        .rounded(px(4.0))
        .bg(background)
        .opacity(move || if works() { 1.0_f32 } else { 0.4 })
        .tooltip(hint(
            control.label,
            control.shortcut.unwrap_or_default(),
            control.hint,
        ));
    let name = move || text(control.label).text_size(px(TEXT)).whitespace_nowrap();
    let shell = match control.kind {
        Kind::Button(cmd) => {
            let mut button = part()
                .flex_1()
                .justify_center()
                .rounded(px(4.0))
                .child(control_icon(ribbon, control));
            if label {
                button = button.gap_1().child(name());
            }
            let button = if cmd() == Cmd::Painter {
                button.on_press_down(move |e: &PressEvent| {
                    if works() {
                        ribbon.painter(e.clicks);
                    }
                })
            } else {
                button.on_press(move || {
                    if works() {
                        ribbon.run(cmd());
                    }
                })
            };
            shell.child(button)
        }
        Kind::Split(cmd, menu) => {
            let main = width - ARROW;
            let mut button = part()
                .w(px(main))
                .justify_center()
                .rounded(px(4.0))
                .on_press(move || {
                    if works() {
                        ribbon.run(cmd());
                    }
                })
                .child(control_icon(ribbon, control));
            if label {
                button = button.gap_1().child(name());
            }
            shell.child(button).child(
                part()
                    .label(format!("{} options", control.label))
                    .w(px(ARROW))
                    .justify_center()
                    .rounded(px(4.0))
                    .on_press(move |e: &PressEvent| {
                        if works() {
                            ribbon.open_menu(menu, below(e, main, BUTTON + 2.0));
                        }
                    })
                    .child(chevron()),
            )
        }
        Kind::Drop(menu) => {
            let mut button = part()
                .flex_1()
                .justify_center()
                .rounded(px(4.0))
                .on_press(move |e: &PressEvent| {
                    if works() {
                        ribbon.open_menu(menu, below(e, 0.0, BUTTON + 2.0));
                    }
                })
                .child(control_icon(ribbon, control));
            if label {
                button = button.gap_1().child(name());
            }
            shell.child(button.child(view().w(px(ARROW)).items_center().child(chevron())))
        }
        Kind::Combo(menu, _) => shell.child(
            part()
                .flex_1()
                .rounded(px(3.0))
                .mr(px(2.0))
                .pl(px(6.0))
                .border(px(1.0))
                .border_color(move || theme().border)
                .on_press(move |e: &PressEvent| {
                    if works() {
                        ribbon.open_menu(menu, below(e, 0.0, BUTTON + 2.0));
                    }
                })
                .child(
                    view().flex_1().overflow_hidden().child(
                        text(move || {
                            ribbon.state(|s| {
                                SharedString::from(match menu {
                                    Menu::FontName => s.font.clone(),
                                    Menu::FontSize => s.size.to_string(),
                                    _ => s.number_name.to_owned(),
                                })
                            })
                        })
                        .text_size(px(TEXT))
                        .whitespace_nowrap(),
                    ),
                )
                .child(view().w(px(ARROW)).items_center().child(chevron())),
        ),
    };
    shell.child(tip(ribbon, level, control.keys))
}

/// A small button of the title bar or the tab row.
fn plain(icon: Icon, size: f32) -> View {
    view()
        .relative()
        .w(px(28.0))
        .h(px(24.0))
        .items_center()
        .justify_center()
        .rounded(px(4.0))
        .hover(|s| s.bg(hover()))
        .child(glyph(icon, size))
}

// ----- The ribbon --------------------------------------------------------------

/// The title bar: Save, Undo, Redo and the workbook's name. Windows draws
/// its buttons at the right.
pub fn title_row(ribbon: Ribbon) -> impl IntoElement {
    let mut quick = view().flex_row().items_center().w(px(150.0)).pl(px(6.0));
    for q in &QUICK {
        let enabled = move || ribbon.state(q.enabled);
        quick = quick.child(
            plain(q.icon, ICON)
                .label(q.label)
                .opacity(move || if enabled() { 1.0_f32 } else { 0.35 })
                .tooltip(hint(q.label, q.shortcut, ""))
                .on_press(move || {
                    if ribbon.grid.ribbon.with_untracked(q.enabled) {
                        ribbon.run((q.cmd)());
                    }
                })
                .child(tip(ribbon, Level::Tabs, q.keys)),
        );
    }
    let name = computed(move || ribbon.grid.read(|m| m.title()));
    title_bar()
        .h(px(TITLE_HEIGHT))
        .bg(AdaptiveColor::from(colors::CHROME))
        .child(quick)
        .child(
            view()
                .flex_1()
                .overflow_hidden()
                .flex_row()
                .justify_center()
                .child(
                    text(move || SharedString::from(name.get()))
                        .text_size(px(TEXT))
                        .flex_shrink(1.0)
                        .truncate(),
                ),
        )
        .child(update_button(ribbon))
}

/// At the right of the title bar, while an update is out or ready: "Update
/// available", "Downloading update 40%", "Restart to update", as VS Code's.
fn update_button(ribbon: Ribbon) -> impl IntoElement {
    let updates = ribbon.updates;
    let label = computed(move || crate::updates::button_text(&updates.phase.get()));
    when(
        move || label.get().is_some(),
        move || {
            let busy =
                move || matches!(updates.phase.get(), crate::updates::Phase::Downloading(..));
            view()
                .flex_row()
                .items_center()
                .gap_1()
                .h(px(24.0))
                .px(px(10.0))
                .mr(px(8.0))
                .rounded(px(12.0))
                .bg(AdaptiveColor::from(colors::GREEN))
                .text_color(AdaptiveColor::from(colors::ON_GREEN))
                .opacity(move || if busy() { 0.8_f32 } else { 1.0 })
                .hover(|s| s.opacity(0.9))
                .label(move || SharedString::from(label.get().unwrap_or_default()))
                .tooltip(hint("What's new, and when it goes in", "", ""))
                .on_press(move || updates.pressed())
                .child(glyph(Icon::Update, 16.0))
                .child(
                    text(move || SharedString::from(label.get().unwrap_or_default()))
                        .text_size(px(TEXT))
                        .whitespace_nowrap(),
                )
        },
    )
}

fn tab_button(
    ribbon: Ribbon,
    label: &'static str,
    keys: &'static str,
    active: impl Fn() -> bool + Copy + 'static,
) -> View {
    view()
        .relative()
        .flex_col()
        .items_center()
        .justify_center()
        .h(px(TABS_HEIGHT))
        .px(px(11.0))
        .rounded(px(4.0))
        .hover(|s| s.bg(hover()))
        .child(
            text(label)
                .text_size(px(13.0))
                .whitespace_nowrap()
                .text_color(move || {
                    if active() {
                        green()
                    } else {
                        theme().foreground
                    }
                }),
        )
        .child(
            view()
                .absolute()
                .left(px(11.0))
                .right(px(11.0))
                .bottom(px(2.0))
                .h(px(2.0))
                .rounded(px(1.0))
                .opacity(move || if active() { 1.0_f32 } else { 0.0 })
                .bg(green()),
        )
        .child(tip(ribbon, Level::Tabs, keys))
}

/// The tab names; double-clicking one collapses the ribbon.
fn tab_row(ribbon: Ribbon) -> impl IntoElement {
    let mut row = view()
        .flex_row()
        .items_center()
        .h(px(TABS_HEIGHT))
        .px(px(6.0))
        .bg(AdaptiveColor::from(colors::CHROME))
        .child(
            tab_button(ribbon, "File", FILE_KEYS, || false)
                .on_press(move || ribbon.open_file_page(false)),
        );
    let button = move |(tab, label, keys): (TabId, &'static str, &'static str)| {
        let active =
            move || ribbon.tab.get() == tab && (!ribbon.collapsed.get() || ribbon.peek.get());
        tab_button(ribbon, label, keys, active).on_press_down(move |e: &PressEvent| {
            let peeking = ribbon.peek.get_untracked() && ribbon.tab.get_untracked() == tab;
            ribbon.dismiss();
            if e.clicks >= 2 {
                ribbon.tab.set(tab);
                ribbon.toggle_collapsed();
            } else if !peeking {
                ribbon.show_tab(tab);
            }
        })
    };
    for tab in TabId::ALL {
        row = row.child(button(tab));
    }
    row = row.child(when(
        move || ribbon.state(|s| s.chart.is_some()),
        move || button(TabId::CHART),
    ));
    row.child(view().flex_1()).child(
        view()
            .flex_row()
            .tooltip(hint("Collapse or show the ribbon", "Ctrl+F1", ""))
            .on_press(move || ribbon.toggle_collapsed())
            .child(
                when(
                    move || ribbon.collapsed.get(),
                    move || plain(Icon::Expand, ICON),
                )
                .otherwise(move || plain(Icon::Collapse, ICON)),
            ),
    )
}

/// A thin vertical line at `x`, where two groups meet, as Excel's.
fn group_line(x: f32) -> View {
    view()
        .absolute()
        .left(px(x - 0.5))
        .top(px(ROW_TOP + 2.0))
        .w(px(1.0))
        .h(px(ROW_HEIGHT + NAMES_HEIGHT - ROW_TOP - 4.0))
        .bg(move || theme().border)
}

/// A group's name, under its buttons.
fn group_name(slot: GroupSlot, name: &'static str) -> View {
    view()
        .absolute()
        .left(px(slot.x))
        .top(px(ROW_HEIGHT))
        .w(px(slot.width))
        .h(px(NAMES_HEIGHT))
        .flex_row()
        .justify_center()
        .child(
            text(name)
                .text_size(px(10.0))
                .whitespace_nowrap()
                .text_color(move || theme().muted_foreground),
        )
}
/// The active tab's groups.
fn groups(ribbon: Ribbon, tab: TabId, layout: &Layout) -> Vec<AnyElement> {
    let level = Level::Tab(tab);
    let specs = tab.groups();
    let top = px(ROW_TOP);
    let mut out: Vec<AnyElement> = Vec::new();
    for (i, &slot) in layout.groups.iter().enumerate() {
        let group = &specs[slot.group];
        if i > 0 {
            out.push(group_line(slot.x).into_element());
        }
        out.push(group_name(slot, group.name).into_element());
        if slot.folded {
            let g = slot.group;
            out.push(
                view()
                    .absolute()
                    .left(px(slot.x + GROUP_PAD))
                    .top(top)
                    .w(px(BUTTON + ARROW))
                    .h(px(BUTTON))
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .rounded(px(4.0))
                    .hover(|s| s.bg(hover()))
                    .tooltip(hint(group.name, "", ""))
                    .on_press(move || ribbon.open_group(g))
                    .child(glyph(group.icon, ICON))
                    .child(chevron())
                    .child(tip(ribbon, level, group.keys))
                    .into_element(),
            );
        }
    }
    for &Slot {
        group,
        control,
        x,
        width,
        label,
    } in &layout.slots
    {
        let control = &specs[group].controls[control];
        out.push(
            view()
                .absolute()
                .left(px(x))
                .top(top)
                .child(control_view(ribbon, level, control, width, label))
                .into_element(),
        );
    }
    if let Some(x) = layout.overflow_x {
        if !layout.groups.is_empty() {
            out.push(group_line(x - GROUP_PAD).into_element());
        }
        out.push(
            view()
                .absolute()
                .left(px(x))
                .top(top)
                .w(px(BUTTON))
                .h(px(BUTTON))
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .hover(|s| s.bg(hover()))
                .tooltip(hint("More commands", "", ""))
                .on_press(move || ribbon.open_overflow())
                .child(glyph(Icon::More, ICON))
                .child(tip(ribbon, level, OVERFLOW_KEYS))
                .into_element(),
        );
    }
    out
}

/// The row of buttons with the group names, and its lower edge.
fn body(ribbon: Ribbon) -> View {
    view()
        .relative()
        .h(px(ROW_HEIGHT + NAMES_HEIGHT + NAMES_GAP + 1.0))
        .bg(AdaptiveColor::from(colors::CHROME))
        .border_b(px(1.0))
        .border_color(move || theme().border)
        .child(dynamic(move || {
            let tab = ribbon.tab.get();
            groups(ribbon, tab, &ribbon.layout.get())
        }))
}

/// The buttons of a folded group or ⋯, in a box under it.
fn flyout_box(ribbon: Ribbon, flyout: &Flyout) -> impl IntoElement {
    let tab = ribbon.tab.get_untracked();
    let level = Level::Tab(tab);
    let specs = tab.groups();
    let mut rows = view().flex_col().gap_1();
    let mut widest = 0.0_f32;
    let many = flyout.rows.len() > 1;
    // What fits in the window beside the padding, border and group name;
    // buttons past it go on another line.
    let names = if many { 84.0 } else { 0.0 };
    let room = (ribbon.width.get_untracked() - 26.0 - names).max(100.0);
    for (g, controls) in &flyout.rows {
        let group = &specs[*g];
        let mut row = view().flex_row().items_center();
        let mut width = 0.0;
        let mut buttons = view().flex_row().flex_wrap().items_center();
        if many {
            row = row.child(
                view().w(px(names)).flex_shrink_0().child(
                    text(group.name)
                        .text_size(px(11.0))
                        .text_color(move || theme().muted_foreground),
                ),
            );
        }
        for &c in controls {
            let control = &group.controls[c];
            let w = control_width(control, control.labelled);
            width += w;
            buttons = buttons.child(control_view(ribbon, level, control, w, control.labelled));
        }
        let width = width.min(room);
        widest = widest.max(names + width);
        rows = rows.child(row.child(buttons.w(px(width))));
    }
    // Inside the window, with its padding and border.
    let x = flyout
        .x
        .min(ribbon.width.get_untracked() - widest - 22.0)
        .max(4.0);
    overlay()
        .absolute()
        .left(px(x))
        .top(px(TITLE_HEIGHT + TABS_HEIGHT + ROW_HEIGHT))
        .p(px(8.0))
        .pb(px(12.0))
        .rounded(px(6.0))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().popover)
        .text_color(move || theme().popover_foreground)
        .shadow_md()
        .on_press_outside(move |_: &Point<Points>| {
            if !ribbon.grid.menu_is_open() {
                ribbon.flyout.set(None);
            }
        })
        .on_cancel(move || ribbon.dismiss())
        .child(rows)
}

/// The tabs, the buttons, what folded groups open, and the prompt strip.
pub fn ribbon_view(ribbon: Ribbon) -> impl IntoElement {
    // Bottom to top, so that the tabs' key tips are painted over the buttons.
    view()
        .flex_col_reverse()
        .on_layout(move |b: &Bounds<Points>| {
            if (ribbon.width.get_untracked() - b.size.width.0).abs() > 0.5 {
                ribbon.width.set(b.size.width.0);
                ribbon.flyout.set(None);
            }
        })
        .child(when(
            move || ribbon.prompt.with(|p| p.is_some()),
            move || prompt_strip(ribbon),
        ))
        .child(when(move || !ribbon.collapsed.get(), move || body(ribbon)))
        .child(tab_row(ribbon))
        .child(when(
            move || ribbon.collapsed.get() && ribbon.peek.get(),
            move || {
                overlay()
                    .absolute()
                    .left(px(0.0))
                    .right(px(0.0))
                    .top(px(TITLE_HEIGHT + TABS_HEIGHT))
                    .shadow_md()
                    .on_press_outside(move |p: &Point<Points>| {
                        // The tabs decide for themselves.
                        if p.y.0 > TITLE_HEIGHT + TABS_HEIGHT && !ribbon.grid.menu_is_open() {
                            ribbon.dismiss();
                        }
                    })
                    .on_cancel(move || ribbon.dismiss())
                    .child(body(ribbon))
            },
        ))
        .child(dynamic(move || {
            ribbon
                .flyout
                .get()
                .map(|f| flyout_box(ribbon, &f).into_element())
                .into_iter()
                .collect::<Vec<_>>()
        }))
}

/// The strip that asks for a value: Enter applies, Escape cancels. (NSH
/// 0.10.1's dialogs draw no text field on Windows.)
fn prompt_strip(ribbon: Ribbon) -> impl IntoElement {
    let (what, start) = ribbon.prompt.get_untracked().unzip();
    let start = start.unwrap_or_default();
    let (label, width) = match what {
        Some(Prompt::FontName) => ("Font name:", 220.0),
        Some(Prompt::FontSize) => ("Font size (1 to 409 points):", 80.0),
        Some(Prompt::RowHeight) => ("Row height (0 to 409.5 points):", 80.0),
        Some(Prompt::ColumnWidth) => ("Column width (0 to 255 characters):", 80.0),
        Some(Prompt::Zoom) | None => ("Zoom (10% to 400%):", 80.0),
    };
    crate::grid::bind("escape", move || ribbon.cancel_prompt());
    let button = |label: &'static str, on_press: fn(Ribbon)| {
        view()
            .px_2()
            .py_1()
            .rounded(px(4.0))
            .border(px(1.0))
            .border_color(move || theme().border)
            .hover(|s| s.bg(hover()))
            .on_press(move || on_press(ribbon))
            .child(text(label).text_sm())
    };
    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .border_b(px(1.0))
        .border_color(move || theme().border)
        .child(text(label).text_sm())
        .child(
            crate::grid::open_selected(input(), &start)
                .w(px(width))
                .px_1()
                .border(px(1.0))
                .border_color(move || theme().border)
                .text_sm()
                .auto_correct(false)
                .value(move || ribbon.prompt.get().map(|(_, t)| t).unwrap_or_default())
                .on_change(move |t: &str| {
                    if let Some((p, _)) = ribbon.prompt.get_untracked() {
                        ribbon.prompt.set(Some((p, t.to_owned())));
                    }
                })
                .on_submit(move |_: &str| ribbon.accept_prompt()),
        )
        .child(button("OK", Ribbon::accept_prompt))
        .child(button("Cancel", Ribbon::cancel_prompt))
}
