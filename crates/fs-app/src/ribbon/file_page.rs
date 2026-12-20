//! The File page, as Excel's Backstage: New, Open, Save, Save As and Exit
//! at the left, the recent files at the right. Escape or ← goes back.

use nsh_base::theme;
use nsh_core::element::{overlay, scroll, svg};
use nsh_core::prelude::*;

use crate::document::display_name;
use crate::ribbon::Ribbon;
use crate::ribbon::icons::Icon;
use crate::ribbon::spec::{Cmd, FileCmd};
use crate::ribbon::view::{self, TITLE_HEIGHT};

/// The page's commands: name, icon, key tip and what it does.
pub const COMMANDS: [(&str, Icon, &str, FileCmd); 7] = [
    ("New", Icon::New, "N", FileCmd::New),
    ("Open...", Icon::Open, "O", FileCmd::Open),
    ("Save", Icon::Save, "S", FileCmd::Save),
    ("Save As...", Icon::SaveAs, "A", FileCmd::SaveAs),
    ("Print...", Icon::Print, "P", FileCmd::Print),
    ("Export to PDF...", Icon::Pdf, "E", FileCmd::ExportPdf),
    ("Exit", Icon::Exit, "X", FileCmd::Exit),
];

/// Its shortcuts, as shown at the right of each command.
const SHORTCUTS: [&str; 7] = ["Ctrl+N", "Ctrl+O", "Ctrl+S", "F12", "Ctrl+P", "", "Alt+F4"];

/// The background of row `index`, when the arrows are on it.
fn marked(ribbon: Ribbon, index: usize) -> AdaptiveColor {
    if ribbon.file_row.get() == Some(index) {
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
        .child(svg(view::source(icon)).w(px(18.0)).h(px(18.0)))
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
                .child(
                    view()
                        .flex_1()
                        .flex_col()
                        .p_6()
                        .gap_3()
                        .child(text("Recent").text_xl().font_weight(FontWeight::SEMIBOLD))
                        .child(scroll().flex_1().child(list)),
                )
        },
    )
}
