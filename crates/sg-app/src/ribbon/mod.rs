//! The ribbon: Excel's tabs with one row of buttons, the Quick Access
//! Toolbar in the title bar, the File page, and key tips. What it holds
//! ([`spec`]), how it folds ([`layout`]) and how keys walk it ([`keys`])
//! are plain Rust, tested without a window; this file runs its commands
//! and menus, [`view`] draws it.
//!
//! Speed: buttons read [`crate::actions::RibbonState`], which the grid
//! sends only when it changes, so scrolling reruns nothing here; only the
//! active tab's buttons exist.

use std::rc::Rc;
use std::time::{Duration, Instant};

use nsh_core::element::desktop::MenuItem;
use nsh_core::prelude::*;
use sg_calc::Axis;
use sg_calc::chart::Kind;
use sg_calc::style::{Color, FormatChange};
use sg_core::format::BorderPreset;

use crate::actions::{Action, RibbonState};
use crate::alt_key;
use crate::chart_edit::ChartAction;
use crate::editing::{Alert, Input};
use crate::files::Files;
use crate::find_bar::Panel;
use crate::formatting::FormatAction;
use crate::grid::{Grid, Hooks};
use crate::printing::page::PrintPage;
use crate::updates::Updates;
use crate::view::ViewAction;

pub mod file_page;
pub mod functions;
pub mod icons;
pub mod keys;
pub mod layout;
pub mod spec;
pub mod view;

use file_page::FilePane;
use keys::{KeyTips, Level, Step, Target};
use layout::Layout;
use spec::{Cmd, Does, Entry, FileCmd, HelpCmd, Menu, MenuContext, Prompt, QUICK, TabId};

/// A key that came before its key tips or menu took the keyboard is
/// followed by its character: dropped if it comes this soon.
const CHARACTER_FOLLOWS: Duration = Duration::from_millis(250);

/// The buttons a folded group or ⋯ shows when pressed.
#[derive(Debug, Clone, PartialEq)]
pub struct Flyout {
    /// Groups and their buttons, a row each.
    pub rows: Vec<(usize, Vec<usize>)>,
    /// The left edge of the button that opened it.
    pub x: f32,
}

/// A color button's last choice, and its 0xRRGGBB for the bar.
type LastColor = (Option<Color>, Option<u32>);

/// The ribbon's state.
#[derive(Clone, Copy)]
pub struct Ribbon {
    pub grid: Grid,
    files: Files,
    print: PrintPage,
    panel: Signal<Option<Panel>>,
    /// The sheet tab being renamed (shared with the sheet tabs).
    renaming: Signal<Option<(u32, String)>>,
    pub tab: Signal<TabId>,
    /// Only the tabs show; a tab pressed shows its buttons over the grid
    /// (`peek`) until a command runs.
    pub collapsed: Signal<bool>,
    pub peek: Signal<bool>,
    pub flyout: Signal<Option<Flyout>>,
    pub file_page: Signal<bool>,
    /// The File page's row the arrows are on: Back, the commands, then
    /// the recent files.
    pub file_row: Signal<Option<usize>>,
    /// What the File page shows at its right: the recent files or Account.
    pub file_pane: Signal<FilePane>,
    pub updates: Updates,
    pub tips: Signal<Option<KeyTips>>,
    pub prompt: Signal<Option<(Prompt, String)>>,
    /// The window's width, and the active tab laid out in it.
    pub width: Signal<f32>,
    pub layout: Memo<Layout>,
    fill: Signal<LastColor>,
    font_color: Signal<LastColor>,
    borders: Signal<BorderPreset>,
    /// The open menu's entries: letters typed before Windows shows the menu
    /// are looked up here.
    menu: Stored<Vec<Entry>>,
    /// When a key was used here whose character may still come.
    used_key: Stored<Option<Instant>>,
    /// The tab to go back to when a chart is let go.
    before_chart: Stored<TabId>,
}

impl Ribbon {
    pub fn new(
        grid: Grid,
        files: Files,
        print: PrintPage,
        panel: Signal<Option<Panel>>,
        renaming: Signal<Option<(u32, String)>>,
        updates: Updates,
    ) -> Self {
        let tab = signal(TabId::Home);
        let width = signal(1200.0_f32);
        let ribbon = Self {
            grid,
            files,
            print,
            panel,
            renaming,
            tab,
            collapsed: signal(false),
            peek: signal(false),
            flyout: signal(None),
            file_page: signal(false),
            file_row: signal(None),
            file_pane: signal(FilePane::Recent),
            updates,
            tips: signal(None),
            prompt: signal(None),
            width,
            layout: computed(move || layout::lay_out(tab.get().groups(), width.get())),
            // Excel starts with yellow, red and the bottom border.
            fill: signal((Some(Color::rgb(0xFF_FF_00)), Some(0xFF_FF_00))),
            font_color: signal((Some(Color::rgb(0xFF_00_00)), Some(0xFF_00_00))),
            borders: signal(BorderPreset::Bottom),
            menu: stored(Vec::new()),
            used_key: stored(None),
            before_chart: stored(TabId::Home),
        };
        // A chart's tab goes when the chart is let go; the one before it
        // comes back.
        let on_chart = computed(move || grid.ribbon.with(|s| s.chart.is_some()));
        effect(move || {
            if on_chart.get() {
                return;
            }
            untracked(|| {
                if tab.get_untracked() == TabId::Chart {
                    tab.set(ribbon.before_chart.with(|b| *b));
                    ribbon.dismiss();
                }
            });
        });
        grid.set_hooks(Hooks {
            key: Rc::new(move |e| ribbon.key(e)),
            character: Rc::new(move || ribbon.eats_character()),
            press: Rc::new(move || ribbon.dismiss()),
            ask: Rc::new(move |prompt| ribbon.ask(prompt)),
            find: Rc::new(move || panel.set(Some(Panel::Find))),
        });
        // Editing a cell ends the key tips.
        let editing = computed(move || grid.ribbon.with(|s| s.editing));
        effect(move || {
            if editing.get() {
                untracked(|| ribbon.dismiss());
            }
        });
        ribbon
    }

    /// What the buttons show.
    pub fn state<R>(self, f: impl FnOnce(&RibbonState) -> R) -> R {
        self.grid.ribbon.with(f)
    }

    // ----- Commands --------------------------------------------------------

    /// Runs a command, then gives the keyboard back to the grid (or the
    /// editor, or what the command opened).
    pub fn run(self, cmd: Cmd) {
        self.dismiss();
        let grid = self.grid;
        let format = |change| grid.send(Input::Format(FormatAction::Set(change)));
        match cmd {
            Cmd::Send(input) => {
                let inserts = matches!(input, Input::Chart(ChartAction::Insert(_)));
                grid.send(input);
                // Excel goes to the new chart's tab.
                if inserts
                    && !self.collapsed.get_untracked()
                    && grid.ribbon.with_untracked(|s| s.chart.is_some())
                {
                    self.show_tab(TabId::Chart);
                }
            }
            Cmd::Paste(special) => grid.paste(special),
            Cmd::Painter => self.painter(1),
            Cmd::Fill(color) => {
                format(FormatChange::Fill(color));
                self.fill.set((color, self.rgb(color)));
            }
            Cmd::FontColor(color) => {
                format(FormatChange::FontColor(color.unwrap_or(Color::Auto)));
                self.font_color.set((color, self.rgb(color)));
            }
            Cmd::LastFill => format(FormatChange::Fill(self.fill.get_untracked().0)),
            Cmd::LastFontColor => format(FormatChange::FontColor(
                self.font_color.get_untracked().0.unwrap_or(Color::Auto),
            )),
            Cmd::Borders(preset) => {
                self.borders.set(preset);
                grid.send(Input::Format(FormatAction::Borders(preset)));
            }
            Cmd::LastBorders => grid.send(Input::Format(FormatAction::Borders(
                self.borders.get_untracked(),
            ))),
            Cmd::File(file) => return self.run_file(file),
            Cmd::Prompt(prompt) => return self.ask(prompt),
            Cmd::Panel(panel) => return self.panel.set(Some(panel)),
            Cmd::Help(help) => {
                grid.refocus();
                return match help {
                    HelpCmd::WhatsNew => self.updates.whats_new(false),
                    HelpCmd::CheckForUpdates => self.updates.check_and_tell(),
                };
            }
            Cmd::RenameSheet => {
                let tab = grid.model.with(|m| {
                    m.tabs()
                        .get(m.sheet as usize)
                        .map(|t| (t.index, t.name.clone()))
                });
                return self.renaming.set(tab);
            }
        }
        grid.refocus();
    }

    fn rgb(self, color: Option<Color>) -> Option<u32> {
        let grid = self.grid;
        color.and_then(|c| grid.model.with(|m| m.workbook.engine().color_rgb(c)))
    }

    /// The format painter's button: once paints once, twice keeps painting,
    /// again stops.
    pub fn painter(self, clicks: u32) {
        let on = self.grid.ribbon.with_untracked(|s| s.painting);
        self.dismiss();
        self.grid.send(Input::Format(if on && clicks < 2 {
            FormatAction::PainterCancel
        } else {
            FormatAction::PainterStart { keep: clicks >= 2 }
        }));
        self.grid.refocus();
    }

    fn run_file(self, file: FileCmd) {
        let files = self.files;
        // Account shows at the right of the page, which stays; again goes
        // back to the recent files.
        if file == FileCmd::Account {
            self.file_pane.update(|p| {
                *p = match p {
                    FilePane::Account => FilePane::Recent,
                    FilePane::Recent => FilePane::Account,
                }
            });
            return;
        }
        self.file_page.set(false);
        self.take_keys();
        self.grid.refocus();
        match file {
            FileCmd::New => files.new_workbook(),
            FileCmd::Open => files.open(None),
            FileCmd::Save => files.save(false),
            FileCmd::SaveAs => files.save(true),
            FileCmd::Recent(i) => {
                if let Some(path) = files.recent_paths().into_iter().nth(i) {
                    files.open(Some(path));
                }
            }
            FileCmd::Pictures => files.insert_pictures(),
            FileCmd::Print => self.print.open(),
            FileCmd::ExportPdf => self.print.export(),
            FileCmd::Exit => files.close(),
            FileCmd::Account => {}
        }
    }

    /// Opens the strip that asks for `prompt`'s value.
    fn ask(self, prompt: Prompt) {
        let start = self.grid.model.with(|m| match prompt {
            Prompt::FontName => m.active_look().font.name,
            Prompt::FontSize => m.active_look().font.size.to_string(),
            Prompt::RowHeight => m.active_size(Axis::Rows).to_string(),
            Prompt::ColumnWidth => m.active_size(Axis::Cols).to_string(),
            Prompt::Zoom => m.sheet_view().zoom.to_string(),
        });
        self.prompt.set(Some((prompt, start)));
    }

    pub fn cancel_prompt(self) {
        self.prompt.set(None);
        self.grid.refocus();
    }

    /// Enter in the prompt: a bad value says so and asks again.
    pub fn accept_prompt(self) {
        let Some((prompt, text)) = self.prompt.get_untracked() else {
            return;
        };
        match answer(prompt, &text) {
            Ok(Some(input)) => {
                self.cancel_prompt();
                self.grid.send(input);
            }
            Ok(None) => self.cancel_prompt(),
            Err(why) => self
                .grid
                .update(|m| m.alerts.push_back(Alert::Refused(why))),
        }
    }

    // ----- Menus -----------------------------------------------------------

    fn entries(self, menu: Menu) -> Vec<Entry> {
        let context = self.grid.model.with(|m| MenuContext {
            state: self.grid.ribbon.get_untracked(),
            styles: match menu {
                Menu::Styles => m.workbook.engine().cell_style_names(),
                _ => Vec::new(),
            },
            tabs: m.tabs().to_vec(),
            sheet: m.sheet,
            kind: match menu {
                Menu::SortFilter => m.active_kind(),
                _ => Default::default(),
            },
            names: match menu {
                Menu::Names => m.defined_names(),
                _ => Vec::new(),
            },
            theme: (0..10)
                .map(|index| {
                    let color = Color::Theme { index, tint: 0.0 };
                    m.workbook.engine().color_rgb(color).unwrap_or(0)
                })
                .collect(),
        });
        menu.entries(&context)
    }

    /// Opens `menu` with its top left corner at `at` (window points).
    pub fn open_menu(self, menu: Menu, at: Point<Points>) {
        // What it was opened from stays until a command runs, as a menu of
        // a folded group's button does in Excel.
        self.tips.set(None);
        self.show(self.entries(menu), at);
    }

    /// Shift+F3: the functions by kind.
    pub fn insert_function(self) {
        let at = Point {
            x: Points(8.0),
            y: Points(view::ROW_BOTTOM),
        };
        self.open_menu(Menu::MoreFunctions, at);
    }

    fn show(self, entries: Vec<Entry>, at: Point<Points>) {
        // The grid has the keyboard once the menu closes with nothing chosen;
        // a command that asks something takes it after.
        self.grid.refocus();
        let items = entries.iter().map(|e| self.item(e)).collect();
        self.menu.replace(entries);
        let ribbon = self;
        self.grid.show_menu_at(items, Some(at), move || {
            ribbon.menu.replace(Vec::new());
        });
    }

    fn item(self, entry: &Entry) -> MenuItem {
        let mark = alt_key::access_keys_work().then_some(alt_key::ACCESS_KEY);
        let label = native_label(entry, mark);
        let item = match &entry.does {
            Does::Separator => return MenuItem::separator(),
            Does::Run(cmd) => {
                let cmd = cmd.clone();
                MenuItem::new(label).on_select(move || self.run(cmd.clone()))
            }
            Does::Sub(entries) if entries.is_empty() => MenuItem::new(label),
            Does::Sub(entries) => MenuItem::submenu(
                label,
                entries.iter().map(|e| self.item(e)).collect::<Vec<_>>(),
            ),
        };
        let item = item.checked(entry.checked).disabled(entry.disabled);
        match &entry.swatch {
            Some(colors) => item.icon(icons::swatch_of(colors)),
            None => item,
        }
    }

    /// Where a menu opened by keys goes: under its button.
    fn under(self, group: usize, control: usize) -> Point<Points> {
        let x = self
            .layout
            .get_untracked()
            .place_of(group, control)
            .map_or(0.0, |(x, _)| x);
        Point {
            x: Points(x),
            y: Points(view::ROW_BOTTOM),
        }
    }

    // ----- Keys --------------------------------------------------------------

    /// Alt (or F10) tapped: shows the key tips, or puts them away.
    pub fn alt_tapped(self) {
        let editing = self.grid.model.with(|m| m.editor.is_some());
        if editing || self.file_page.get_untracked() || self.grid.menu_is_open() {
            return;
        }
        if self.tips.get_untracked().is_some() {
            self.dismiss();
            return;
        }
        // From the name box or a strip, the keys go to the grid first.
        self.grid.focus.focus();
        self.set_tips(Some(self.first_tips()));
    }

    /// The tabs' key tips.
    fn first_tips(self) -> KeyTips {
        KeyTips {
            chart: self.grid.ribbon.with_untracked(|s| s.chart.is_some()),
            ..KeyTips::default()
        }
    }

    fn set_tips(self, tips: Option<KeyTips>) {
        self.tips.set(tips);
        self.take_keys();
    }

    /// The grid's canvas hands every key here while tips or the File page
    /// show.
    fn take_keys(self) {
        let all = self.tips.get_untracked().is_some() || self.file_page.get_untracked();
        self.grid.take_all_keys(all);
    }

    /// Closes what the ribbon has open over the window.
    pub fn dismiss(self) {
        self.set_tips(None);
        self.flyout.set(None);
        self.peek.set(false);
    }

    pub fn open_file_page(self, tips: bool) {
        self.dismiss();
        self.grid.focus.focus();
        self.file_row.set(None);
        self.file_pane.set(FilePane::Recent);
        self.file_page.set(true);
        self.set_tips(tips.then(KeyTips::default));
    }

    pub fn close_file_page(self) {
        self.file_page.set(false);
        self.dismiss();
        self.grid.refocus();
    }

    pub fn toggle_collapsed(self) {
        self.dismiss();
        self.collapsed.update(|c| *c = !*c);
    }

    /// Shows `tab`'s buttons; while collapsed, over the grid.
    pub fn show_tab(self, tab: TabId) {
        self.flyout.set(None);
        let was = self.tab.get_untracked();
        if tab == TabId::Chart && was != TabId::Chart {
            self.before_chart.replace(was);
        }
        self.tab.set(tab);
        if self.collapsed.get_untracked() {
            self.peek.set(true);
        }
    }

    /// Whether the character that comes now belongs to a key used here.
    fn eats_character(self) -> bool {
        self.used_key
            .replace(None)
            .is_some_and(|at| at.elapsed() < CHARACTER_FOLLOWS)
            || self.tips.get_untracked().is_some()
            || self.file_page.get_untracked()
    }

    /// A key on the grid, before the grid's own use. Whether it was used.
    fn key(self, e: &KeyEvent) -> bool {
        let m = e.modifiers;
        let letter = letter_of(e);
        let mark = || {
            if letter.is_some() && !e.default_prevented && !m.alt && !m.ctrl {
                self.used_key.replace(Some(Instant::now()));
            }
        };
        if self.grid.menu_is_open() {
            // Windows has not shown the menu yet, or the key would be its.
            let entries = self.menu.with(|m| m.clone());
            if entries.is_empty() {
                return false;
            }
            mark();
            if let Some(c) = letter {
                self.pick(c, entries);
            }
            return true;
        }
        if self.file_page.get_untracked() {
            mark();
            self.file_key(e, letter);
            return true;
        }
        if self.tips.get_untracked().is_some() {
            mark();
            self.tip_key(e, letter);
            return true;
        }
        if m.alt && !m.ctrl && self.grid.model.with(|m| m.editor.is_none()) {
            if let Some(c) = letter {
                // Alt held with the first letter.
                self.set_tips(Some(self.first_tips()));
                self.step(c);
                if self
                    .tips
                    .get_untracked()
                    .is_some_and(|t| t.level == Level::Tabs)
                {
                    self.set_tips(None);
                }
                return true;
            }
            if e.code.as_ref() == "Equal" && !m.shift {
                self.run(Cmd::Send(Input::Action(Action::AutoSum("SUM"))));
                return true;
            }
            // Excel's default chart.
            if e.key.as_ref() == "F1" && !m.shift {
                self.run(Cmd::Send(Input::Chart(ChartAction::Insert(Kind::Column))));
                return true;
            }
        }
        false
    }

    fn tip_key(self, e: &KeyEvent, letter: Option<char>) {
        match (e.key.as_ref(), letter) {
            ("Shift" | "Control" | "AltGraph", _) => {}
            ("Alt", _) if e.repeat => {}
            ("Escape", _) => {
                let mut tips = self.tips.get_untracked().unwrap_or_default();
                let open = self.flyout.get_untracked().is_some();
                if open {
                    self.flyout.set(None);
                } else if tips.back() == Step::Close {
                    self.dismiss();
                } else {
                    if tips.level == Level::Tabs {
                        self.peek.set(false);
                    }
                    self.set_tips(Some(tips));
                }
            }
            (_, Some(c)) => self.step(c),
            _ => self.dismiss(),
        }
    }

    /// A letter while key tips show.
    fn step(self, c: char) {
        let mut tips = self.tips.get_untracked().unwrap_or_default();
        let step = tips.letter(c);
        let Step::Reached(target) = step else {
            return self.set_tips(Some(tips));
        };
        match target {
            Target::File => self.open_file_page(true),
            Target::Tab(tab) => {
                self.show_tab(tab);
                self.set_tips(Some(tips));
            }
            Target::Quick(i) => {
                let quick = &QUICK[i];
                if self.grid.ribbon.with_untracked(quick.enabled) {
                    self.run((quick.cmd)());
                } else {
                    self.dismiss();
                }
            }
            Target::Control { group, control } => {
                let spec = &self.tab.get_untracked().groups()[group].controls[control];
                match (spec.menu(), spec.main()) {
                    (Some(menu), _) => {
                        self.set_tips(None);
                        self.open_menu(menu, self.under(group, control));
                    }
                    (None, Some(cmd)) => self.run(cmd),
                    (None, None) => self.dismiss(),
                }
            }
            Target::Group(g) => {
                if self.layout.get_untracked().group_button(g).is_some() {
                    self.open_group(g);
                }
                self.set_tips(Some(tips));
            }
            Target::Overflow => {
                self.open_overflow();
                self.set_tips(Some(tips));
            }
        }
    }

    /// Opens a folded group's buttons.
    pub fn open_group(self, group: usize) {
        let controls = (0..self.tab.get_untracked().groups()[group].controls.len()).collect();
        let x = self
            .layout
            .get_untracked()
            .group_button(group)
            .map_or(0.0, |(x, _)| x);
        self.flyout.set(Some(Flyout {
            rows: vec![(group, controls)],
            x,
        }));
    }

    /// Opens what is behind ⋯.
    pub fn open_overflow(self) {
        let layout = self.layout.get_untracked();
        if let Some(x) = layout.overflow_x {
            self.flyout.set(Some(Flyout {
                rows: layout.overflow,
                x,
            }));
        }
    }

    /// A letter for a menu Windows hasn't shown yet: what its key tip does.
    fn pick(self, c: char, entries: Vec<Entry>) {
        let found = entries
            .into_iter()
            .find(|e| e.key.is_some_and(|k| k.eq_ignore_ascii_case(&c)) && !e.disabled);
        let Some(entry) = found else { return };
        match entry.does {
            Does::Run(cmd) => {
                self.grid.close_menu();
                self.run(cmd);
            }
            // The menu is on its way; the next letter looks in here.
            Does::Sub(entries) => {
                self.grid.close_menu();
                let at = self.menu_place();
                self.show(entries, at);
            }
            Does::Separator => {}
        }
    }

    /// Where the last menu opened.
    fn menu_place(self) -> Point<Points> {
        self.grid.last_menu_place().unwrap_or(Point {
            x: Points(0.0),
            y: Points(view::ROW_BOTTOM),
        })
    }

    fn file_key(self, e: &KeyEvent, letter: Option<char>) {
        if e.key.as_ref() == "Escape" {
            return self.close_file_page();
        }
        // The recent files are rows only while they show.
        let recent = match self.file_pane.get_untracked() {
            FilePane::Recent => self.files.recent_paths().len(),
            FilePane::Account => 0,
        };
        let count = 1 + file_page::COMMANDS.len() + recent;
        let at = self.file_row.get_untracked();
        match e.key.as_ref() {
            "ArrowDown" => return self.file_row.set(Some(next_row(at, count, true))),
            "ArrowUp" => return self.file_row.set(Some(next_row(at, count, false))),
            "Enter" => {
                return match at {
                    None => {}
                    Some(0) => self.close_file_page(),
                    Some(i) => self.run(Cmd::File(match file_page::COMMANDS.get(i - 1) {
                        Some((_, _, _, cmd)) => *cmd,
                        None => FileCmd::Recent(i - 1 - file_page::COMMANDS.len()),
                    })),
                };
            }
            _ => {}
        }
        let Some(c) = letter else { return };
        if let Some((_, _, _, cmd)) = file_page::COMMANDS
            .iter()
            .find(|(_, _, key, _)| key.starts_with(c))
        {
            return self.run(Cmd::File(*cmd));
        }
        if let Some(n) = c.to_digit(10)
            && n > 0
            && (n as usize) <= recent
        {
            self.run(Cmd::File(FileCmd::Recent(n as usize - 1)));
        }
    }
}

/// The File page's row after `at` (or before it), around its ends.
fn next_row(at: Option<usize>, count: usize, down: bool) -> usize {
    match (at, down) {
        // Past Back, to the first command.
        (None, true) => 1,
        (None, false) | (Some(0), false) => count - 1,
        (Some(i), true) => (i + 1) % count,
        (Some(i), false) => i - 1,
    }
}

/// What a prompt's `text` asks for: `None` when it was left empty, or what
/// is wrong with it.
fn answer(prompt: Prompt, text: &str) -> Result<Option<Input>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let set = |change| Input::Format(FormatAction::Set(change));
    let number = || {
        text.replace(',', ".")
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .ok_or_else(|| "Type a number.".to_owned())
    };
    Ok(Some(match prompt {
        Prompt::FontName => set(FormatChange::FontName(text.to_owned())),
        Prompt::FontSize => {
            let size = number()?;
            if !(1.0..=409.0).contains(&size) {
                return Err("Font size must be between 1 and 409 points.".to_owned());
            }
            // Excel keeps halves.
            set(FormatChange::FontSize((size * 2.0).round() / 2.0))
        }
        Prompt::RowHeight => Input::Action(Action::RowHeight(number()?)),
        Prompt::ColumnWidth => Input::Action(Action::ColumnWidth(number()?)),
        Prompt::Zoom => {
            let text = text.trim_end_matches('%').trim_end();
            let percent = text.parse::<u32>().ok().filter(|p| (10..=400).contains(p));
            let percent = percent.ok_or("Type a whole number from 10 to 400.")?;
            Input::View(ViewAction::Zoom(percent))
        }
    }))
}

/// The letter or digit of a key, uppercase, by what it types.
fn letter_of(e: &KeyEvent) -> Option<char> {
    let mut chars = e.key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphanumeric() => Some(c.to_ascii_uppercase()),
        _ => None,
    }
}

/// An entry's label for a Windows menu: `mark` before its key tip's
/// letter, its shortcut at the right. NSH escapes `&` in items, but not in
/// submenus' labels.
fn native_label(entry: &Entry, mark: Option<char>) -> String {
    let mut label = String::with_capacity(entry.label.len() + 8);
    // The letter at a word's start before one inside a word.
    let place = entry.key.and_then(|k| {
        let at = |starts: bool| {
            let mut before = ' ';
            entry.label.char_indices().find_map(|(i, c)| {
                let start = !before.is_alphanumeric();
                before = c;
                (c.eq_ignore_ascii_case(&k) && (start || !starts)).then_some(i)
            })
        };
        at(true).or_else(|| at(false))
    });
    for (i, c) in entry.label.char_indices() {
        if Some(i) == place {
            label.extend(mark);
        }
        if c == '&' && matches!(entry.does, Does::Sub(_)) {
            label.push('&');
        }
        label.push(c);
    }
    if let Some(shortcut) = entry.shortcut {
        label.push('\t');
        label.push_str(shortcut);
    }
    label
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_walk_the_file_page() {
        assert_eq!(next_row(None, 7, true), 1);
        assert_eq!(next_row(None, 7, false), 6);
        assert_eq!(next_row(Some(6), 7, true), 0);
        assert_eq!(next_row(Some(0), 7, false), 6);
        assert_eq!(next_row(Some(3), 7, false), 2);
    }

    #[test]
    fn every_menu_key_is_a_letter_of_its_label() {
        fn check(entries: &[Entry]) {
            for e in entries {
                if let Some(k) = e.key {
                    let label = native_label(e, Some('_'));
                    assert!(label.contains('_'), "{k} isn't in {label:?}");
                }
                if let Does::Sub(sub) = &e.does {
                    check(sub);
                }
            }
        }
        for (tab, _, _) in TabId::every() {
            for control in tab.groups().iter().flat_map(|g| g.controls) {
                if let Some(menu) = control.menu() {
                    check(&menu.entries(&MenuContext::default()));
                }
            }
        }
    }

    #[test]
    fn ampersands_and_shortcuts_in_native_labels() {
        let entries = Menu::Merge.entries(&MenuContext::default());
        assert_eq!(native_label(&entries[0], Some('_')), "Merge & _Center");
        let entries = Menu::FillCells.entries(&MenuContext::default());
        assert_eq!(native_label(&entries[0], Some('_')), "_Down\tCtrl+D");
    }

    #[test]
    fn prompts_check_what_is_typed() {
        assert_eq!(answer(Prompt::RowHeight, "  "), Ok(None));
        assert_eq!(
            answer(Prompt::RowHeight, "20,5"),
            Ok(Some(Input::Action(Action::RowHeight(20.5))))
        );
        assert!(answer(Prompt::ColumnWidth, "wide").is_err());
        assert!(answer(Prompt::ColumnWidth, "inf").is_err());
        assert!(answer(Prompt::FontSize, "500").is_err());
        assert_eq!(
            answer(Prompt::FontSize, "10.4"),
            Ok(Some(Input::Format(FormatAction::Set(
                FormatChange::FontSize(10.5)
            ))))
        );
    }
}
