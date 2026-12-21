//! The File page, as Excel's Backstage: New, Open, Save, Save As and Exit
//! at the left, the recent files at the right, or Account: the version and
//! updates. Escape or ← goes back.

use nsh_base::theme;
use nsh_core::element::{overlay, scroll};
use nsh_core::prelude::*;

use crate::document::display_name;
use crate::ribbon::Ribbon;
use crate::ribbon::icons::Icon;
use crate::ribbon::spec::{Cmd, FileCmd};
use crate::ribbon::view::{self, TITLE_HEIGHT};
use crate::updates::{self, Phase, Updates};

/// What the page shows at its right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilePane {
    Recent,
    Account,
}

/// The page's commands: name, icon, key tip and what it does.
pub const COMMANDS: [(&str, Icon, &str, FileCmd); 8] = [
    ("New", Icon::New, "N", FileCmd::New),
    ("Open...", Icon::Open, "O", FileCmd::Open),
    ("Save", Icon::Save, "S", FileCmd::Save),
    ("Save As...", Icon::SaveAs, "A", FileCmd::SaveAs),
    ("Print...", Icon::Print, "P", FileCmd::Print),
    ("Export to PDF...", Icon::Pdf, "E", FileCmd::ExportPdf),
    ("Account", Icon::Account, "D", FileCmd::Account),
    ("Exit", Icon::Exit, "X", FileCmd::Exit),
];

/// Its shortcuts, as shown at the right of each command.
const SHORTCUTS: [&str; 8] = [
    "Ctrl+N", "Ctrl+O", "Ctrl+S", "F12", "Ctrl+P", "", "", "Alt+F4",
];

/// The background of row `index`, when the arrows are on it (or it is the
/// pane that shows).
fn marked(ribbon: Ribbon, index: usize) -> AdaptiveColor {
    let account = COMMANDS
        .iter()
        .position(|(_, _, _, cmd)| *cmd == FileCmd::Account)
        .map(|i| i + 1);
    let showing = account == Some(index) && ribbon.file_pane.get() == FilePane::Account;
    if ribbon.file_row.get() == Some(index) || showing {
        view::hover()
    } else {
        AdaptiveColor::TRANSPARENT
    }
}

fn row(
    ribbon: Ribbon,
    index: usize,
    icon: Icon,
    label: &'static str,
    hint: &'static str,
    key: &'static str,
) -> View {
    view()
        .relative()
        .flex_row()
        .items_center()
        .gap_3()
        .h(px(38.0))
        .px_3()
        .rounded(px(4.0))
        .bg(move || marked(ribbon, index))
        .hover(|s| s.bg(view::hover()))
        .child(view::glyph(icon, 20.0))
        .child(view().flex_1().child(text(label).text_sm()))
        .child(
            text(hint)
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
        .child(when(
            move || !key.is_empty() && ribbon.tips.get().is_some(),
            move || view::badge(key).absolute().left(px(4.0)).top(px(20.0)),
        ))
}

/// The page over the window while it is open (under the title bar).
pub fn file_page(ribbon: Ribbon) -> impl IntoElement {
    when(
        move || ribbon.file_page.get(),
        move || {
            let mut side = view()
                .flex_col()
                .w(px(230.0))
                .p_2()
                .gap_1()
                .bg(move || theme().muted)
                .border_r(px(1.0))
                .border_color(move || theme().border)
                .child(
                    row(ribbon, 0, Icon::Back, "Back", "Esc", "")
                        .on_press(move || ribbon.close_file_page()),
                );
            for (i, ((label, icon, key, cmd), hint)) in
                COMMANDS.into_iter().zip(SHORTCUTS).enumerate()
            {
                side = side.child(
                    row(ribbon, i + 1, icon, label, hint, key)
                        .on_press(move || ribbon.run(Cmd::File(cmd))),
                );
            }
            overlay()
                .absolute()
                .left(px(0.0))
                .right(px(0.0))
                .top(px(TITLE_HEIGHT))
                .bottom(px(0.0))
                .flex_row()
                .bg(move || theme().background)
                .text_color(move || theme().foreground)
                .child(side)
                .child(when(
                    move || ribbon.file_pane.get() == FilePane::Recent,
                    move || recent_pane(ribbon),
                ))
                .child(when(
                    move || ribbon.file_pane.get() == FilePane::Account,
                    move || {
                        view()
                            .flex_1()
                            .flex_col()
                            .p_6()
                            .child(scroll().flex_1().child(account(ribbon.updates)))
                    },
                ))
        },
    )
}

/// The recent files, at the right of the page.
fn recent_pane(ribbon: Ribbon) -> View {
    let recent = ribbon.files.recent_paths();
    let mut list = view().flex_col().gap_1();
    if recent.is_empty() {
        list = list.child(
            text("Workbooks you open or save show here.")
                .text_sm()
                .text_color(move || theme().muted_foreground),
        );
    }
    for (i, path) in recent.into_iter().enumerate() {
        let folder = path
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let number = i + 1;
        list = list.child(
            view()
                .relative()
                .flex_col()
                .px_3()
                .py_2()
                .rounded(px(4.0))
                .bg(move || marked(ribbon, 1 + COMMANDS.len() + i))
                .hover(|s| s.bg(view::hover()))
                .on_press(move || ribbon.run(Cmd::File(FileCmd::Recent(i))))
                .child(text(display_name(&path)).text_sm())
                .child(
                    text(folder)
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                )
                .child(when(
                    move || number < 10 && ribbon.tips.get().is_some(),
                    move || {
                        view::badge(format!("{number}"))
                            .absolute()
                            .left(px(0.0))
                            .top(px(24.0))
                    },
                )),
        );
    }
    view()
        .flex_1()
        .flex_col()
        .p_6()
        .gap_3()
        .child(text("Recent").text_xl().font_weight(FontWeight::SEMIBOLD))
        .child(scroll().flex_1().child(list))
}

/// A button of the Account pane.
fn pane_button(label: impl IntoReactive<SharedString>, on_press: impl Fn() + 'static) -> View {
    view()
        .flex_row()
        .items_center()
        .h(px(30.0))
        .px_3()
        .rounded(px(4.0))
        .border(px(1.0))
        .border_color(move || theme().border)
        .hover(|s| s.bg(view::hover()))
        .on_press(on_press)
        .child(text(label).text_sm().whitespace_nowrap())
}

/// Account, as Excel's: the product, its version and the updates.
fn account(updates: Updates) -> impl IntoElement {
    let status = move || -> SharedString {
        match updates.phase.get() {
            Phase::Checking => "Checking for updates...".into(),
            Phase::Available(v) => format!("Version {v} is available.").into(),
            Phase::Downloading(v, Some(p)) => format!("Downloading version {v}: {p}%").into(),
            Phase::Downloading(v, None) => format!("Downloading version {v}...").into(),
            Phase::Ready(v) => {
                format!("Version {v} is ready: it goes in when {APP} restarts.").into()
            }
            Phase::Idle => updates.note.get().unwrap_or_default().into(),
        }
    };
    let mut updating = view().flex_col().gap_3();
    if updates.can_update() {
        let automatic = move || updates.automatic.get();
        updating = updating
            .child(
                view()
                    .flex_row()
                    .gap_2()
                    .child(
                        pane_button("Check for Updates", move || updates.check_now())
                            .label("Check for Updates"),
                    )
                    .child(when(
                        move || {
                            matches!(updates.phase.get(), Phase::Available(_) | Phase::Ready(_))
                        },
                        move || {
                            pane_button(
                                move || {
                                    SharedString::from(
                                        updates::button_text(&updates.phase.get())
                                            .unwrap_or_default(),
                                    )
                                },
                                move || updates.pressed(),
                            )
                        },
                    )),
            )
            .child(text(status).text_sm())
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .label("Install updates automatically")
                    .on_press(move || updates.set_automatic(!updates.automatic.get_untracked()))
                    .child(crate::dialogs::tick_box(16.0, automatic))
                    .child(text("Install updates automatically").text_sm()),
            )
            .child(
                text(
                    "Updates download by themselves and go in when you close the app. \
                     Turned off, the title bar tells you when one is out.",
                )
                .text_xs()
                .text_color(move || theme().muted_foreground),
            );
    } else {
        updating = updating.child(
            text("This copy wasn't installed with the installer, so it doesn't update itself.")
                .text_sm()
                .text_color(move || theme().muted_foreground),
        );
    }
    view()
        .flex_col()
        .gap_4()
        .max_w(px(560.0))
        .child(text("Account").text_xl().font_weight(FontWeight::SEMIBOLD))
        .child(
            view()
                .flex_col()
                .gap_1()
                .child(
                    text("Product Information")
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(text(APP).text_lg())
                .child(
                    text(format!("Version {}", updates::VERSION))
                        .text_sm()
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(
            view()
                .flex_col()
                .gap_2()
                .child(text("Updates").text_sm().font_weight(FontWeight::SEMIBOLD))
                .child(updating),
        )
}

const APP: &str = crate::document::APP_NAME;
