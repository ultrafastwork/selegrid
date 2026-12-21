//! What the ribbon holds: its tabs, groups and buttons in Excel's order,
//! with Excel's names, shortcuts and key tips, and the menus they open.
//! Data only: [`crate::ribbon::layout`] places it, the views draw it and
//! [`crate::ribbon::keys`] reads its key tips.

use sg_calc::Axis;
use sg_calc::style::{Color, FormatChange, HAlign, Underline, VAlign};
use sg_core::fill::FillDirection;
use sg_core::format::{BorderPreset, MergeKind, codes};

use crate::actions::{Action, Freeze, RibbonState, SIZES};
use crate::chart_edit::{ChartAction, ChartPage, ChartState};
use crate::clipboard::{PasteKind, PasteSpecial};
use crate::data::{ColumnKind, DataAction};
use crate::editing::Input;
use crate::filters::FilterAction;
use crate::find_bar::Panel;
use crate::format_cells::FormatPage;
use crate::formatting::FormatAction;
use crate::model::{GridKey, Mods};
use crate::printing::page::{FITS, MARGINS};
use crate::printing::setup::{PageAction, Part};
use crate::ribbon::functions::Category;
use crate::ribbon::icons::Icon;
use crate::rules::{BARS, Quick as QuickRule, RuleAction, SCALES, What, scale};
use crate::sheets::{LineAction, SheetAction, SheetTab, TAB_THEME_COLORS, rgb_tab_color};
use crate::shortcuts::QuickKey;
use crate::valid::ValidAction;
use crate::view::ViewAction;
use sg_calc::chart::{Kind as ChartKind, Side};
use sg_calc::cond::BarStyle;
use sg_calc::page::PAPERS;
use sg_calc::{CondKind, SheetColor};

/// The fonts the font menu offers (Windows 11 has them all).
pub const FONTS: [&str; 14] = [
    "Aptos",
    "Arial",
    "Calibri",
    "Calibri Light",
    "Cambria",
    "Candara",
    "Consolas",
    "Courier New",
    "Georgia",
    "Segoe UI",
    "Tahoma",
    "Times New Roman",
    "Trebuchet MS",
    "Verdana",
];

/// Excel's Standard Colors.
pub const STANDARD_COLORS: [(&str, u32); 10] = [
    ("Dark Red", 0xC0_00_00),
    ("Red", 0xFF_00_00),
    ("Orange", 0xFF_C0_00),
    ("Yellow", 0xFF_FF_00),
    ("Light Green", 0x92_D0_50),
    ("Green", 0x00_B0_50),
    ("Light Blue", 0x00_B0_F0),
    ("Blue", 0x00_70_C0),
    ("Dark Blue", 0x00_20_60),
    ("Purple", 0x70_30_A0),
];

/// The theme's colors, as Excel's color menus name them.
pub(crate) const THEME_COLORS: [(&str, u32); 10] = [
    ("White, Background 1", 0),
    ("Black, Text 1", 1),
    ("Background 2", 2),
    ("Text 2", 3),
    ("Accent 1", 4),
    ("Accent 2", 5),
    ("Accent 3", 6),
    ("Accent 4", 7),
    ("Accent 5", 8),
    ("Accent 6", 9),
];

/// Excel's Orientation menu: name, key tip and rotation.
const ORIENTATIONS: [(&str, char, u32); 6] = [
    ("Angle Counterclockwise", 'O', 45),
    ("Angle Clockwise", 'L', 135),
    ("Vertical Text", 'V', 255),
    ("Rotate Text Up", 'U', 90),
    ("Rotate Text Down", 'D', 180),
    ("No Rotation", 'N', 0),
];

/// The key tips of [`BorderPreset::ALL`], as Excel's Borders menu.
const BORDER_KEYS: [char; 13] = [
    'O', 'P', 'L', 'R', 'N', 'A', 'S', 'T', 'B', 'H', 'D', 'C', 'U',
];

/// Accounting Number Format's currencies: name, key tip, format code.
const CURRENCIES: [(&str, char, &str); 5] = [
    ("$ English (United States)", 'E', codes::ACCOUNTING),
    (
        "£ English (United Kingdom)",
        'U',
        "_-[$£-809]* #,##0.00_-;\\-[$£-809]* #,##0.00_-;_-[$£-809]* \"-\"??_-;_-@_-",
    ),
    (
        "€ Euro (€ 123)",
        'R',
        "_([$€-2] * #,##0.00_);_([$€-2] * \\(#,##0.00\\);_([$€-2] * \"-\"??_);_(@_)",
    ),
    (
        "¥ Japanese",
        'J',
        "_ [$¥-411]* #,##0.00_ ;_ [$¥-411]* \\-#,##0.00_ ;_ [$¥-411]* \"-\"??_ ;_ @_ ",
    ),
    (
        "CHF French (Switzerland)",
        'F',
        "_ [$CHF-100C]* #,##0.00_ ;_ [$CHF-100C]* \\-#,##0.00_ ;_ [$CHF-100C]* \"-\"??_ ;_ @_ ",
    ),
];

/// A file command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileCmd {
    New,
    Open,
    Save,
    SaveAs,
    /// The n-th recent file.
    Recent(usize),
    /// Insert > Pictures asks for files.
    Pictures,
    /// The Print page.
    Print,
    ExportPdf,
    /// The version, updates and their settings, at the right of the page.
    Account,
    Exit,
}

/// A value asked for in the strip under the ribbon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prompt {
    FontName,
    FontSize,
    RowHeight,
    ColumnWidth,
    /// Percent.
    Zoom,
}

/// What a button or menu entry does.
#[derive(Debug, Clone, PartialEq)]
pub enum Cmd {
    /// Straight to the model.
    Send(Input),
    Paste(PasteSpecial),
    /// The format painter (a double click keeps painting).
    Painter,
    /// These three remember the choice for the button's main part.
    Fill(Option<Color>),
    FontColor(Option<Color>),
    Borders(BorderPreset),
    LastFill,
    LastFontColor,
    LastBorders,
    File(FileCmd),
    Prompt(Prompt),
    Panel(Panel),
    /// Renames the active sheet in its tab.
    RenameSheet,
    Help(HelpCmd),
}

/// The Help tab's commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpCmd {
    WhatsNew,
    CheckForUpdates,
}

fn act(action: Action) -> Cmd {
    Cmd::Send(Input::Action(action))
}

fn format(action: FormatAction) -> Cmd {
    Cmd::Send(Input::Format(action))
}

fn quick(key: QuickKey) -> Cmd {
    Cmd::Send(Input::Quick(key))
}

fn format_window() -> Cmd {
    quick(QuickKey::FormatCells(FormatPage::Number))
}

fn page(action: PageAction) -> Cmd {
    Cmd::Send(Input::Page(action))
}

fn view(action: ViewAction) -> Cmd {
    Cmd::Send(Input::View(action))
}

fn data(action: DataAction) -> Cmd {
    Cmd::Send(Input::Data(action))
}

fn chart(action: ChartAction) -> Cmd {
    Cmd::Send(Input::Chart(action))
}

fn filter(action: FilterAction) -> Cmd {
    data(DataAction::Filter(action))
}

fn number(code: &str) -> Cmd {
    format(FormatAction::Set(FormatChange::NumberFormat(
        code.to_owned(),
    )))
}

fn key(key: GridKey) -> Cmd {
    Cmd::Send(Input::Key(key, Mods::default()))
}

/// A menu a button opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    Paste,
    FontName,
    FontSize,
    Underline,
    Borders,
    Fill,
    FontColor,
    Orientation,
    Merge,
    NumberFormat,
    Accounting,
    Styles,
    Conditional,
    Insert,
    Delete,
    Format,
    AutoSum,
    FillCells,
    Clear,
    SortFilter,
    Find,
    Freeze,
    Zoom,
    Functions(Category),
    MoreFunctions,
    Names,
    Pictures,
    ColumnChart,
    ChartElement,
    Margins,
    PageWay,
    Paper,
    PrintArea,
    Breaks,
    PagesWide,
    PagesTall,
    PageScale,
}

/// What a menu entry does.
#[derive(Debug, Clone, PartialEq)]
pub enum Does {
    Run(Cmd),
    Sub(Vec<Entry>),
    Separator,
}

/// A line of a menu.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub label: String,
    /// Its key tip: the letter that picks it while the menu is open.
    pub key: Option<char>,
    pub shortcut: Option<&'static str>,
    pub checked: bool,
    pub disabled: bool,
    /// The color it stands for (0xRRGGBB), drawn beside it; a color
    /// scale's from the lowest.
    pub swatch: Option<Vec<u32>>,
    pub does: Does,
}

impl Entry {
    fn new(label: impl Into<String>, key: impl Into<Option<char>>, cmd: Cmd) -> Self {
        Self {
            label: label.into(),
            key: key.into(),
            shortcut: None,
            checked: false,
            disabled: false,
            swatch: None,
            does: Does::Run(cmd),
        }
    }

    fn sub(label: impl Into<String>, key: impl Into<Option<char>>, entries: Vec<Entry>) -> Self {
        Self {
            disabled: entries.is_empty(),
            does: Does::Sub(entries),
            ..Self::new(label, key, Cmd::LastFill)
        }
    }

    fn separator() -> Self {
        Self {
            does: Does::Separator,
            ..Self::new("", None, Cmd::LastFill)
        }
    }

    fn shortcut(mut self, shortcut: &'static str) -> Self {
        self.shortcut = Some(shortcut);
        self
    }

    fn checked(mut self, on: bool) -> Self {
        self.checked = on;
        self
    }

    fn disabled(mut self, on: bool) -> Self {
        self.disabled = on;
        self
    }

    fn colors(mut self, colors: &[u32]) -> Self {
        self.swatch = Some(colors.to_vec());
        self
    }

    fn swatch(mut self, rgb: Option<u32>) -> Self {
        self.swatch = rgb.map(|c| vec![c]);
        self
    }
}

/// What the menus show of the workbook.
#[derive(Debug, Clone, Default)]
pub struct MenuContext {
    pub state: RibbonState,
    pub styles: Vec<String>,
    pub tabs: Vec<SheetTab>,
    pub sheet: u32,
    pub names: Vec<String>,
    /// What the active cell's column holds: it names the sort orders.
    pub kind: ColumnKind,
    /// The workbook's theme colors (0xRRGGBB), by theme index.
    pub theme: Vec<u32>,
}

impl Menu {
    pub fn entries(self, cx: &MenuContext) -> Vec<Entry> {
        let state = &cx.state;
        let lines =
            |label: &str, k: char, a: LineAction| Entry::new(label, k, Cmd::Send(Input::Lines(a)));
        match self {
            Menu::Paste => {
                let item = |label: &str, k: char, what, transpose, skip_blanks| {
                    Entry::new(
                        label,
                        k,
                        Cmd::Paste(PasteSpecial {
                            what,
                            transpose,
                            skip_blanks,
                        }),
                    )
                };
                vec![
                    item("Paste", 'P', PasteKind::All, false, false).shortcut("Ctrl+V"),
                    item("Formulas", 'F', PasteKind::Formulas, false, false),
                    item("Values", 'V', PasteKind::Values, false, false),
                    item("Formatting", 'R', PasteKind::Formats, false, false),
                    item("Validation", 'N', PasteKind::Validation, false, false),
                    Entry::separator(),
                    item("Transpose", 'T', PasteKind::All, true, false),
                    item("Values, Transposed", 'A', PasteKind::Values, true, false),
                    item("Skip Blanks", 'B', PasteKind::All, false, true),
                ]
            }
            Menu::FontName => {
                let mut items: Vec<Entry> = FONTS
                    .iter()
                    .map(|&name| {
                        Entry::new(
                            name,
                            None,
                            format(FormatAction::Set(FormatChange::FontName(name.to_owned()))),
                        )
                        .checked(name == state.font)
                    })
                    .collect();
                items.push(Entry::separator());
                items.push(Entry::new(
                    "Other Font...",
                    None,
                    Cmd::Prompt(Prompt::FontName),
                ));
                items
            }
            Menu::FontSize => {
                let mut items: Vec<Entry> = SIZES
                    .iter()
                    .map(|&size| {
                        Entry::new(
                            format!("{size}"),
                            None,
                            format(FormatAction::Set(FormatChange::FontSize(size))),
                        )
                        .checked((size - state.size).abs() < 0.01)
                    })
                    .collect();
                items.push(Entry::separator());
                items.push(Entry::new(
                    "Other Size...",
                    None,
                    Cmd::Prompt(Prompt::FontSize),
                ));
                items
            }
            Menu::Underline => [
                ("Underline", 'U', Underline::Single),
                ("Double Underline", 'D', Underline::Double),
            ]
            .into_iter()
            .map(|(label, k, u)| {
                Entry::new(label, k, format(FormatAction::Underline(u)))
                    .checked(state.underline == u)
            })
            .collect(),
            Menu::Borders => {
                let mut items = Vec::new();
                for (i, (&(preset, name), &k)) in
                    BorderPreset::ALL.iter().zip(&BORDER_KEYS).enumerate()
                {
                    // Excel's groups: sides, whole blocks, styled edges.
                    if matches!(i, 4 | 8) {
                        items.push(Entry::separator());
                    }
                    items.push(Entry::new(name, k, Cmd::Borders(preset)));
                }
                items
            }
            Menu::Fill => color_entries(cx, "No Fill", 'N', Cmd::Fill),
            Menu::FontColor => color_entries(cx, "Automatic", 'A', Cmd::FontColor),
            Menu::Orientation => ORIENTATIONS
                .iter()
                .map(|&(label, k, r)| {
                    Entry::new(
                        label,
                        k,
                        format(FormatAction::Set(FormatChange::Rotation(r))),
                    )
                    .checked(r != 0 && r == state.rotation)
                })
                .collect(),
            Menu::Merge => vec![
                Entry::new(
                    "Merge & Center",
                    'C',
                    format(FormatAction::Merge(MergeKind::Center)),
                ),
                Entry::new(
                    "Merge Across",
                    'A',
                    format(FormatAction::Merge(MergeKind::Across)),
                ),
                Entry::new(
                    "Merge Cells",
                    'M',
                    format(FormatAction::Merge(MergeKind::Cells)),
                ),
                Entry::new("Unmerge Cells", 'U', format(FormatAction::Unmerge)),
            ],
            Menu::NumberFormat => {
                let keys = ['G', 'N', 'C', 'A', 'S', 'L', 'T', 'P', 'F', 'E', 'X'];
                let mut items: Vec<Entry> = codes::MENU
                    .iter()
                    .zip(keys)
                    .map(|(&(name, code), k)| {
                        Entry::new(name, k, number(code)).checked(code == state.number_code)
                    })
                    .collect();
                items.push(Entry::separator());
                items.push(Entry::new("More Number Formats...", 'M', format_window()));
                items
            }
            Menu::Accounting => {
                let mut items: Vec<Entry> = CURRENCIES
                    .iter()
                    .map(|&(name, k, code)| {
                        Entry::new(name, k, number(code)).checked(code == state.number_code)
                    })
                    .collect();
                items.push(Entry::separator());
                items.push(Entry::new(
                    "More Accounting Formats...",
                    'M',
                    format_window(),
                ));
                items
            }
            Menu::Conditional => conditional_entries(),
            Menu::Styles => cx
                .styles
                .iter()
                .map(|name| {
                    Entry::new(
                        name.as_str(),
                        None,
                        format(FormatAction::Style(name.clone())),
                    )
                })
                .collect(),
            Menu::Insert => vec![
                Entry::new(
                    "Insert Cells...",
                    'I',
                    quick(QuickKey::AskCells { insert: true }),
                ),
                lines("Insert Sheet Rows", 'R', LineAction::Insert(Axis::Rows)),
                lines("Insert Sheet Columns", 'C', LineAction::Insert(Axis::Cols)),
                Entry::separator(),
                Entry::new(
                    "Insert Sheet",
                    'S',
                    Cmd::Send(Input::Sheet(SheetAction::InsertBefore)),
                )
                .shortcut("Shift+F11"),
            ],
            Menu::Delete => vec![
                Entry::new(
                    "Delete Cells...",
                    'D',
                    quick(QuickKey::AskCells { insert: false }),
                ),
                lines("Delete Sheet Rows", 'R', LineAction::Delete(Axis::Rows)),
                lines("Delete Sheet Columns", 'C', LineAction::Delete(Axis::Cols)),
                Entry::separator(),
                Entry::new(
                    "Delete Sheet",
                    'S',
                    Cmd::Send(Input::Sheet(SheetAction::AskDelete(cx.sheet))),
                ),
            ],
            Menu::Format => format_entries(cx),
            Menu::AutoSum => [
                ("Sum", 'S', "SUM"),
                ("Average", 'A', "AVERAGE"),
                ("Count Numbers", 'C', "COUNT"),
                ("Max", 'M', "MAX"),
                ("Min", 'I', "MIN"),
            ]
            .into_iter()
            .map(|(label, k, f)| {
                let entry = Entry::new(label, k, act(Action::AutoSum(f)));
                if f == "SUM" {
                    entry.shortcut("Alt+=")
                } else {
                    entry
                }
            })
            .collect(),
            Menu::FillCells => vec![
                Entry::new("Down", 'D', key(GridKey::FillDown)).shortcut("Ctrl+D"),
                Entry::new("Right", 'R', key(GridKey::FillRight)).shortcut("Ctrl+R"),
                Entry::new("Up", 'U', act(Action::Fill(FillDirection::Up))),
                Entry::new("Left", 'L', act(Action::Fill(FillDirection::Left))),
            ],
            Menu::Clear => vec![
                Entry::new("Clear All", 'A', act(Action::ClearAll)),
                Entry::new(
                    "Clear Formats",
                    'F',
                    format(FormatAction::Set(FormatChange::Clear)),
                ),
                Entry::new("Clear Contents", 'C', key(GridKey::Delete)).shortcut("Del"),
            ],
            Menu::SortFilter => {
                let [up, down] = cx.kind.orders();
                vec![
                    Entry::new(
                        format!("Sort {up}"),
                        'S',
                        data(DataAction::Sort { descending: false }),
                    ),
                    Entry::new(
                        format!("Sort {down}"),
                        'O',
                        data(DataAction::Sort { descending: true }),
                    ),
                    Entry::new("Custom Sort...", 'U', data(DataAction::CustomSort(None))),
                    Entry::separator(),
                    Entry::new("Filter", 'F', filter(FilterAction::Toggle))
                        .shortcut("Ctrl+Shift+L")
                        .checked(state.filter),
                    Entry::new("Clear", 'C', filter(FilterAction::Clear))
                        .disabled(!state.filtering),
                    Entry::new("Reapply", 'Y', filter(FilterAction::Reapply))
                        .shortcut("Ctrl+Alt+L")
                        .disabled(!state.filtering),
                ]
            }
            Menu::Find => vec![
                Entry::new("Find...", 'F', Cmd::Panel(Panel::Find)).shortcut("Ctrl+F"),
                Entry::new("Replace...", 'R', Cmd::Panel(Panel::Replace)).shortcut("Ctrl+H"),
                Entry::new("Go To...", 'G', Cmd::Panel(Panel::GoTo)).shortcut("Ctrl+G"),
            ],
            Menu::Freeze => vec![
                Entry::new(
                    if state.frozen {
                        "Unfreeze Panes"
                    } else {
                        "Freeze Panes"
                    },
                    'F',
                    act(Action::Freeze(Freeze::Panes)),
                ),
                Entry::new("Freeze Top Row", 'R', act(Action::Freeze(Freeze::TopRow))),
                Entry::new(
                    "Freeze First Column",
                    'C',
                    act(Action::Freeze(Freeze::FirstColumn)),
                ),
            ],
            Menu::Zoom => {
                let percent = |p: u32, k: Option<char>| {
                    Entry::new(format!("{p}%"), k, view(ViewAction::Zoom(p)))
                        .checked(state.zoom == p)
                };
                vec![
                    percent(200, Some('2')),
                    percent(150, Some('1')),
                    percent(100, Some('0')),
                    percent(75, Some('7')),
                    percent(50, Some('5')),
                    percent(25, None),
                    Entry::separator(),
                    Entry::new("Fit Selection", 'F', view(ViewAction::ZoomToSelection)),
                    Entry::new("Custom...", 'C', Cmd::Prompt(Prompt::Zoom)),
                ]
            }
            Menu::Functions(category) => function_entries(category),
            Menu::MoreFunctions => Category::MORE
                .iter()
                .map(|&(category, name, k)| Entry::sub(name, k, function_entries(category)))
                .collect(),
            Menu::ColumnChart => vec![
                Entry::new(
                    "Clustered Column",
                    'C',
                    chart(ChartAction::Insert(ChartKind::Column)),
                ),
                Entry::new(
                    "Clustered Bar",
                    'B',
                    chart(ChartAction::Insert(ChartKind::Bar)),
                ),
            ],
            Menu::Margins => {
                let keys = ['N', 'W', 'R'];
                let named = MARGINS.iter().zip(keys).map(|(&(name, m), k)| {
                    Entry::new(
                        format!("{name} ({} in sides, {} in top and bottom)", m.left, m.top),
                        k,
                        page(PageAction::Margins(m)),
                    )
                    .checked(state.page.margins == m)
                });
                let more = Entry::new(
                    "Custom Margins...",
                    'A',
                    page(PageAction::Open(Part::Margins)),
                );
                named.chain([Entry::separator(), more]).collect()
            }
            Menu::PageWay => [("Portrait", 'P', false), ("Landscape", 'L', true)]
                .into_iter()
                .map(|(name, k, on)| {
                    Entry::new(name, k, page(PageAction::Landscape(on)))
                        .checked(state.page.landscape == on)
                })
                .collect(),
            Menu::Paper => PAPERS
                .iter()
                .map(|p| {
                    let size = format!(
                        "{} ({:.1} x {:.1} in)",
                        p.name,
                        p.width / 72.0,
                        p.height / 72.0
                    );
                    Entry::new(size, None, page(PageAction::Paper(p.id)))
                        .checked(state.page.paper == p.id)
                })
                .chain([
                    Entry::separator(),
                    Entry::new(
                        "More Paper Sizes...",
                        'M',
                        page(PageAction::Open(Part::Page)),
                    ),
                ])
                .collect(),
            Menu::PrintArea => vec![
                Entry::new("Set Print Area", 'S', page(PageAction::SetArea)),
                Entry::new("Clear Print Area", 'C', page(PageAction::ClearArea))
                    .disabled(!state.page.has_area),
                Entry::new("Add to Print Area", 'A', page(PageAction::AddArea))
                    .disabled(!state.page.has_area),
            ],
            Menu::Breaks => vec![
                Entry::new("Insert Page Break", 'I', page(PageAction::InsertBreak)),
                Entry::new("Remove Page Break", 'R', page(PageAction::RemoveBreak))
                    .disabled(!state.page.has_breaks),
                Entry::new("Reset All Page Breaks", 'A', page(PageAction::ResetBreaks))
                    .disabled(!state.page.has_breaks),
            ],
            Menu::PagesWide => pages_entries(state.page.fit.0, PageAction::FitWide),
            Menu::PagesTall => pages_entries(state.page.fit.1, PageAction::FitTall),
            Menu::PageScale => {
                let on = |p: u32| state.page.fit == (0, 0) && state.page.scale == p;
                let percent = [200, 150, 125, 100, 90, 80, 75, 70, 60, 50, 40, 25];
                let fits = FITS
                    .iter()
                    .zip(['N', 'S', 'C', 'R'])
                    .map(|(&(name, fit), k)| {
                        Entry::new(name, k, page(PageAction::Fit(fit)))
                            .checked(fit.is_some_and(|f| f == state.page.fit))
                    });
                percent
                    .into_iter()
                    .map(|p| {
                        Entry::new(format!("{p}%"), None, page(PageAction::Scale(p))).checked(on(p))
                    })
                    .chain([Entry::separator()])
                    .chain(fits)
                    .chain([
                        Entry::separator(),
                        Entry::new("Custom...", 'O', page(PageAction::Open(Part::Page))),
                    ])
                    .collect()
            }
            Menu::ChartElement => chart_element_entries(&state.chart.unwrap_or_default()),
            Menu::Pictures => vec![Entry::sub(
                "Place over Cells",
                'O',
                vec![Entry::new(
                    "This Device...",
                    'D',
                    Cmd::File(FileCmd::Pictures),
                )],
            )],
            Menu::Names => {
                if cx.names.is_empty() {
                    return vec![
                        Entry::new("No names in this workbook", None, Cmd::LastFill).disabled(true),
                    ];
                }
                cx.names
                    .iter()
                    .map(|name| Entry::new(name.as_str(), None, act(Action::Name(name.clone()))))
                    .collect()
            }
        }
    }
}

/// Home > Styles > Conditional Formatting, with Excel's key tips.
fn chart_element_entries(now: &ChartState) -> Vec<Entry> {
    let more = || {
        let cmd = chart(ChartAction::Edit(ChartPage::Titles));
        [Entry::separator(), Entry::new("More Options...", 'M', cmd)]
    };
    let mut axes = Vec::new();
    for (label, k, across, on) in [
        ("Primary Horizontal", 'H', true, now.across),
        ("Primary Vertical", 'V', false, now.down),
    ] {
        if let Some(on) = on {
            let cmd = chart(ChartAction::AxisTitle { across });
            axes.push(Entry::new(label, k, cmd).checked(on));
        }
    }
    if !axes.is_empty() {
        axes.extend(more());
    }
    let mut title = vec![
        Entry::new("None", 'N', chart(ChartAction::Title(false))).checked(!now.title),
        Entry::new("Above Chart", 'A', chart(ChartAction::Title(true))).checked(now.title),
    ];
    title.extend(more());
    let mut legend: Vec<Entry> = [
        ("None", 'N', None),
        ("Right", 'R', Some(Side::Right)),
        ("Top", 'T', Some(Side::Top)),
        ("Left", 'L', Some(Side::Left)),
        ("Bottom", 'B', Some(Side::Bottom)),
    ]
    .into_iter()
    .map(|(label, k, side)| {
        Entry::new(label, k, chart(ChartAction::Legend(side))).checked(now.legend == side)
    })
    .collect();
    legend.extend(more());
    vec![
        Entry::sub("Axis Titles", 'A', axes),
        Entry::sub("Chart Title", 'C', title),
        Entry::sub("Legend", 'L', legend),
    ]
}

fn conditional_entries() -> Vec<Entry> {
    let rule = |action| data(DataAction::Rules(action));
    let more = |what| Entry::new("More Rules...", 'M', rule(RuleAction::New(what)));
    let quick = |items: &[(&str, char, QuickRule)], what| {
        let mut entries: Vec<Entry> = items
            .iter()
            .map(|&(label, k, q)| Entry::new(label, k, rule(RuleAction::Quick(q))))
            .collect();
        entries.extend([Entry::separator(), more(what)]);
        entries
    };
    let top = |top, percent| QuickRule::Top { top, percent };
    let average = |above| QuickRule::Average { above };
    let bars = |gradient: bool| -> Vec<Entry> {
        BARS.iter()
            .map(|&(name, rgb)| {
                let bar = CondKind::Bar(BarStyle::preset(rgb, gradient));
                Entry::new(name, None, rule(RuleAction::Add(bar))).colors(&[rgb])
            })
            .collect()
    };
    let mut scales: Vec<Entry> = SCALES
        .iter()
        .map(|&(name, colors)| {
            Entry::new(name, None, rule(RuleAction::Add(scale(colors)))).colors(colors)
        })
        .collect();
    scales.extend([Entry::separator(), more(What::TwoColors)]);
    vec![
        Entry::sub(
            "Highlight Cells Rules",
            'H',
            quick(
                &[
                    ("Greater Than...", 'G', QuickRule::Greater),
                    ("Less Than...", 'L', QuickRule::Less),
                    ("Between...", 'B', QuickRule::Between),
                    ("Equal To...", 'E', QuickRule::Equal),
                    ("Text that Contains...", 'T', QuickRule::Text),
                    ("A Date Occurring...", 'A', QuickRule::Date),
                    ("Duplicate Values...", 'D', QuickRule::Duplicate),
                ],
                What::Value,
            ),
        ),
        Entry::sub(
            "Top/Bottom Rules",
            'T',
            quick(
                &[
                    ("Top 10 Items...", 'T', top(true, false)),
                    ("Top 10%...", 'P', top(true, true)),
                    ("Bottom 10 Items...", 'B', top(false, false)),
                    ("Bottom 10%...", 'O', top(false, true)),
                    ("Above Average...", 'A', average(true)),
                    ("Below Average...", 'V', average(false)),
                ],
                What::Top,
            ),
        ),
        Entry::separator(),
        Entry::sub(
            "Data Bars",
            'D',
            vec![
                Entry::sub("Gradient Fill", 'G', bars(true)),
                Entry::sub("Solid Fill", 'S', bars(false)),
                Entry::separator(),
                more(What::Bar),
            ],
        ),
        Entry::sub("Color Scales", 'S', scales),
        Entry::separator(),
        Entry::new("New Rule...", 'N', rule(RuleAction::New(What::Value))),
        Entry::sub(
            "Clear Rules",
            'C',
            vec![
                Entry::new(
                    "Clear Rules from Selected Cells",
                    'S',
                    rule(RuleAction::Clear { sheet: false }),
                ),
                Entry::new(
                    "Clear Rules from Entire Sheet",
                    'E',
                    rule(RuleAction::Clear { sheet: true }),
                ),
            ],
        ),
        Entry::new("Manage Rules...", 'R', rule(RuleAction::Manage)),
    ]
}

fn function_entries(category: Category) -> Vec<Entry> {
    category
        .names()
        .into_iter()
        .map(|name| Entry::new(name, None, act(Action::Function(name.to_owned()))))
        .collect()
}

/// "No Fill"/"Automatic", the theme colors, the standard colors.
fn color_entries(
    cx: &MenuContext,
    none: &str,
    none_key: char,
    cmd: fn(Option<Color>) -> Cmd,
) -> Vec<Entry> {
    let theme = THEME_COLORS
        .iter()
        .map(|&(name, index)| {
            Entry::new(name, None, cmd(Some(Color::Theme { index, tint: 0.0 })))
                .swatch(cx.theme.get(index as usize).copied())
        })
        .collect();
    let mut items = vec![
        Entry::new(none, none_key, cmd(None)),
        Entry::separator(),
        Entry::sub("Theme Colors", 'T', theme),
    ];
    items.extend(
        STANDARD_COLORS.iter().map(|&(name, rgb)| {
            Entry::new(name, None, cmd(Some(Color::rgb(rgb)))).swatch(Some(rgb))
        }),
    );
    items
}

/// The Cells group's Format menu: sizes, visibility, the sheet.
fn format_entries(cx: &MenuContext) -> Vec<Entry> {
    let lines = |label: &str, k: char, shortcut, a: LineAction| {
        Entry::new(label, k, Cmd::Send(Input::Lines(a))).shortcut(shortcut)
    };
    let sheet = cx.sheet;
    let sheet_cmd = |a: SheetAction| Cmd::Send(Input::Sheet(a));
    let visible: Vec<u32> = cx
        .tabs
        .iter()
        .filter(|t| !t.hidden)
        .map(|t| t.index)
        .collect();
    let at = visible.iter().position(|&i| i == sheet);
    let left = at.and_then(|i| i.checked_sub(1)).map(|i| visible[i]);
    let right = at.and_then(|i| visible.get(i + 1)).copied();
    let hidden: Vec<Entry> = cx
        .tabs
        .iter()
        .filter(|t| t.hidden)
        .map(|t| {
            Entry::new(
                t.name.as_str(),
                None,
                sheet_cmd(SheetAction::Unhide(t.index)),
            )
        })
        .collect();
    let color = |c: Option<SheetColor>| sheet_cmd(SheetAction::Color(sheet, c));
    let theme = TAB_THEME_COLORS
        .iter()
        .map(|&(name, i)| {
            Entry::new(name, None, color(Some(SheetColor::Theme(i, 0.0))))
                .swatch(cx.theme.get(i as usize).copied())
        })
        .collect();
    let mut colors = vec![
        Entry::new("No Color", 'N', color(None)),
        Entry::separator(),
        Entry::sub("Theme Colors", 'T', theme),
    ];
    colors.extend(STANDARD_COLORS.iter().map(|&(name, rgb)| {
        Entry::new(name, None, color(Some(rgb_tab_color(rgb)))).swatch(Some(rgb))
    }));
    vec![
        Entry::new("Row Height...", 'H', Cmd::Prompt(Prompt::RowHeight)),
        Entry::new("AutoFit Row Height", 'A', act(Action::AutofitRows)),
        Entry::separator(),
        Entry::new("Column Width...", 'W', Cmd::Prompt(Prompt::ColumnWidth)),
        Entry::new("AutoFit Column Width", 'I', act(Action::AutofitColumns)),
        Entry::separator(),
        Entry::sub(
            "Hide & Unhide",
            'U',
            vec![
                lines("Hide Rows", 'R', "Ctrl+9", LineAction::Hide(Axis::Rows)),
                lines("Hide Columns", 'C', "Ctrl+0", LineAction::Hide(Axis::Cols)),
                Entry::new("Hide Sheet", 'S', sheet_cmd(SheetAction::Hide(sheet))),
                Entry::separator(),
                lines(
                    "Unhide Rows",
                    'O',
                    "Ctrl+Shift+9",
                    LineAction::Unhide(Axis::Rows),
                ),
                lines(
                    "Unhide Columns",
                    'L',
                    "Ctrl+Shift+0",
                    LineAction::Unhide(Axis::Cols),
                ),
                Entry::sub("Unhide Sheet", 'H', hidden),
            ],
        ),
        Entry::separator(),
        Entry::new("Rename Sheet", 'R', Cmd::RenameSheet),
        Entry::new(
            "Move Sheet Left",
            'M',
            sheet_cmd(SheetAction::Move {
                from: sheet,
                to: left.unwrap_or(sheet),
            }),
        )
        .disabled(left.is_none()),
        Entry::new(
            "Move Sheet Right",
            'G',
            sheet_cmd(SheetAction::Move {
                from: sheet,
                to: right.unwrap_or(sheet),
            }),
        )
        .disabled(right.is_none()),
        Entry::sub("Tab Color", 'T', colors),
        Entry::separator(),
        Entry::new("Format Cells...", 'E', format_window()).shortcut("Ctrl+1"),
    ]
}

/// How a control looks and acts.
#[derive(Debug, Clone, Copy)]
pub enum Kind {
    /// Acts when pressed.
    Button(fn() -> Cmd),
    /// Its main part acts, its ▾ opens the menu.
    Split(fn() -> Cmd, Menu),
    /// Opens the menu.
    Drop(Menu),
    /// Shows a value and opens the menu (`width` points wide).
    Combo(Menu, f32),
}

/// A ribbon button.
#[derive(Debug, Clone, Copy)]
pub struct Control {
    /// Its name, shown beside the icon when there is room (`labelled`) and
    /// in the tooltip.
    pub label: &'static str,
    pub labelled: bool,
    pub shortcut: Option<&'static str>,
    /// What its tooltip says under the name.
    pub hint: &'static str,
    pub keys: &'static str,
    pub icon: Icon,
    pub kind: Kind,
    /// Shown pressed.
    pub on: Option<fn(&RibbonState) -> bool>,
    /// Goes to the overflow before its group folds.
    pub rare: bool,
    /// Works while a cell is edited.
    pub while_editing: bool,
}

impl Control {
    const fn new(label: &'static str, keys: &'static str, icon: Icon, kind: Kind) -> Self {
        Self {
            label,
            labelled: false,
            shortcut: None,
            hint: "",
            keys,
            icon,
            kind,
            on: None,
            rare: false,
            while_editing: false,
        }
    }

    const fn labelled(mut self) -> Self {
        self.labelled = true;
        self
    }

    const fn shortcut(mut self, shortcut: &'static str) -> Self {
        self.shortcut = Some(shortcut);
        self
    }

    const fn hint(mut self, hint: &'static str) -> Self {
        self.hint = hint;
        self
    }

    const fn on(mut self, on: fn(&RibbonState) -> bool) -> Self {
        self.on = Some(on);
        self
    }

    const fn rare(mut self) -> Self {
        self.rare = true;
        self
    }

    const fn while_editing(mut self) -> Self {
        self.while_editing = true;
        self
    }

    pub fn menu(&self) -> Option<Menu> {
        match self.kind {
            Kind::Button(_) => None,
            Kind::Split(_, menu) | Kind::Drop(menu) | Kind::Combo(menu, _) => Some(menu),
        }
    }

    pub fn main(&self) -> Option<Cmd> {
        match self.kind {
            Kind::Button(f) | Kind::Split(f, _) => Some(f()),
            Kind::Drop(_) | Kind::Combo(..) => None,
        }
    }
}

/// A group of controls with its name under it.
#[derive(Debug)]
pub struct Group {
    pub name: &'static str,
    pub icon: Icon,
    /// The key tip of its ▾ button once folded (Excel's start with Z).
    pub keys: &'static str,
    pub controls: &'static [Control],
    /// The order it folds in when the window narrows (1 first); 0: it
    /// holds so little that folding saves nothing.
    pub folds: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TabId {
    Home,
    Insert,
    PageLayout,
    Formulas,
    Data,
    View,
    Help,
    /// Only while a chart is selected.
    Chart,
}

impl TabId {
    /// The tabs that hold something, in Excel's order: name and key tip.
    /// Review (R) comes with its features.
    pub const ALL: [(TabId, &'static str, &'static str); 7] = [
        (TabId::Home, "Home", "H"),
        (TabId::Insert, "Insert", "N"),
        (TabId::PageLayout, "Page Layout", "P"),
        (TabId::Formulas, "Formulas", "M"),
        (TabId::Data, "Data", "A"),
        (TabId::View, "View", "W"),
        (TabId::Help, "Help", "Y2"),
    ];

    /// The tab that comes with a selected chart.
    pub const CHART: (TabId, &'static str, &'static str) = (TabId::Chart, "Chart Design", "JC");

    /// With the one that comes and goes.
    pub fn every() -> impl Iterator<Item = (TabId, &'static str, &'static str)> {
        Self::ALL.into_iter().chain([Self::CHART])
    }

    pub fn groups(self) -> &'static [Group] {
        match self {
            TabId::Chart => CHART,
            TabId::Home => HOME,
            TabId::Insert => INSERT,
            TabId::PageLayout => PAGE_LAYOUT,
            TabId::Formulas => FORMULAS,
            TabId::Data => DATA,
            TabId::View => VIEW,
            TabId::Help => HELP,
        }
    }
}

/// The File tab's key tip.
pub const FILE_KEYS: &str = "F";

/// A Quick Access Toolbar button.
#[derive(Debug)]
pub struct Quick {
    pub label: &'static str,
    pub shortcut: &'static str,
    pub keys: &'static str,
    pub icon: Icon,
    pub cmd: fn() -> Cmd,
    pub enabled: fn(&RibbonState) -> bool,
}

pub static QUICK: [Quick; 3] = [
    Quick {
        label: "Save",
        shortcut: "Ctrl+S",
        keys: "1",
        icon: Icon::Save,
        cmd: || Cmd::File(FileCmd::Save),
        enabled: |_| true,
    },
    Quick {
        label: "Undo",
        shortcut: "Ctrl+Z",
        keys: "2",
        icon: Icon::Undo,
        cmd: || key(GridKey::Undo),
        enabled: |s| s.can_undo && !s.editing,
    },
    Quick {
        label: "Redo",
        shortcut: "Ctrl+Y",
        keys: "3",
        icon: Icon::Redo,
        cmd: || key(GridKey::Redo),
        enabled: |s| s.can_redo && !s.editing,
    },
];

/// The overflow button's key tip.
pub const OVERFLOW_KEYS: &str = "ZO";

static HOME: &[Group] = &[
    Group {
        name: "Clipboard",
        icon: Icon::Paste,
        keys: "ZC",
        folds: 6,
        controls: &[
            Control::new(
                "Paste",
                "V",
                Icon::Paste,
                Kind::Split(|| Cmd::Paste(PasteSpecial::default()), Menu::Paste),
            )
            .shortcut("Ctrl+V")
            .hint("Add what is on the clipboard. The arrow has Paste Special's choices."),
            Control::new(
                "Cut",
                "X",
                Icon::Cut,
                Kind::Button(|| Cmd::Send(Input::Copy { cut: true })),
            )
            .shortcut("Ctrl+X"),
            Control::new(
                "Copy",
                "C",
                Icon::Copy,
                Kind::Button(|| Cmd::Send(Input::Copy { cut: false })),
            )
            .shortcut("Ctrl+C"),
            Control::new(
                "Format Painter",
                "FP",
                Icon::Painter,
                Kind::Button(|| Cmd::Painter),
            )
            .hint(
                "Copy the selection's look onto other cells. Double-click to paint several times.",
            )
            .on(|s| s.painting),
        ],
    },
    Group {
        name: "Font",
        icon: Icon::FontColor,
        keys: "ZF",
        folds: 5,
        controls: &[
            Control::new(
                "Font",
                "FF",
                Icon::FontColor,
                Kind::Combo(Menu::FontName, 100.0),
            ),
            Control::new(
                "Font Size",
                "FS",
                Icon::GrowFont,
                Kind::Combo(Menu::FontSize, 42.0),
            ),
            Control::new(
                "Increase Font Size",
                "FG",
                Icon::GrowFont,
                Kind::Button(|| act(Action::GrowFont(true))),
            )
            .rare(),
            Control::new(
                "Decrease Font Size",
                "FK",
                Icon::ShrinkFont,
                Kind::Button(|| act(Action::GrowFont(false))),
            )
            .rare(),
            Control::new(
                "Bold",
                "1",
                Icon::Bold,
                Kind::Button(|| format(FormatAction::Bold)),
            )
            .shortcut("Ctrl+B")
            .on(|s| s.bold),
            Control::new(
                "Italic",
                "2",
                Icon::Italic,
                Kind::Button(|| format(FormatAction::Italic)),
            )
            .shortcut("Ctrl+I")
            .on(|s| s.italic),
            Control::new(
                "Underline",
                "3",
                Icon::Underline,
                Kind::Split(
                    || format(FormatAction::Underline(Underline::Single)),
                    Menu::Underline,
                ),
            )
            .shortcut("Ctrl+U")
            .on(|s| s.underline != Underline::None),
            Control::new(
                "Strikethrough",
                "4",
                Icon::Strike,
                Kind::Button(|| format(FormatAction::Strike)),
            )
            .shortcut("Ctrl+5")
            .on(|s| s.strike),
            Control::new(
                "Borders",
                "B",
                Icon::Borders,
                Kind::Split(|| Cmd::LastBorders, Menu::Borders),
            )
            .hint("The last border used; the arrow has them all."),
            Control::new(
                "Fill Color",
                "H",
                Icon::FillColor,
                Kind::Split(|| Cmd::LastFill, Menu::Fill),
            ),
            Control::new(
                "Font Color",
                "FC",
                Icon::FontColor,
                Kind::Split(|| Cmd::LastFontColor, Menu::FontColor),
            ),
        ],
    },
    Group {
        name: "Alignment",
        icon: Icon::AlignLeft,
        keys: "ZA",
        folds: 4,
        controls: &[
            Control::new(
                "Top Align",
                "AT",
                Icon::AlignTop,
                Kind::Button(|| format(FormatAction::VAlign(VAlign::Top))),
            )
            .on(|s| s.vertical == VAlign::Top),
            Control::new(
                "Middle Align",
                "AM",
                Icon::AlignMiddle,
                Kind::Button(|| format(FormatAction::VAlign(VAlign::Center))),
            )
            .on(|s| s.vertical == VAlign::Center),
            Control::new(
                "Bottom Align",
                "AB",
                Icon::AlignBottom,
                Kind::Button(|| format(FormatAction::VAlign(VAlign::Bottom))),
            )
            .on(|s| s.vertical == VAlign::Bottom),
            Control::new(
                "Align Left",
                "AL",
                Icon::AlignLeft,
                Kind::Button(|| format(FormatAction::Align(HAlign::Left))),
            )
            .on(|s| s.horizontal == HAlign::Left),
            Control::new(
                "Center",
                "AC",
                Icon::AlignCenter,
                Kind::Button(|| format(FormatAction::Align(HAlign::Center))),
            )
            .on(|s| s.horizontal == HAlign::Center),
            Control::new(
                "Align Right",
                "AR",
                Icon::AlignRight,
                Kind::Button(|| format(FormatAction::Align(HAlign::Right))),
            )
            .on(|s| s.horizontal == HAlign::Right),
            Control::new(
                "Orientation",
                "FQ",
                Icon::Orientation,
                Kind::Drop(Menu::Orientation),
            )
            .on(|s| s.rotation != 0),
            Control::new(
                "Decrease Indent",
                "5",
                Icon::IndentLess,
                Kind::Button(|| format(FormatAction::Indent(-1))),
            )
            .rare(),
            Control::new(
                "Increase Indent",
                "6",
                Icon::IndentMore,
                Kind::Button(|| format(FormatAction::Indent(1))),
            )
            .rare(),
            Control::new(
                "Wrap Text",
                "W",
                Icon::Wrap,
                Kind::Button(|| format(FormatAction::Wrap)),
            )
            .labelled()
            .hint("Show long text on several lines.")
            .on(|s| s.wrap),
            Control::new(
                "Merge & Center",
                "M",
                Icon::Merge,
                Kind::Split(
                    || format(FormatAction::Merge(MergeKind::Center)),
                    Menu::Merge,
                ),
            )
            .hint("Join the selected cells into one and center it.")
            .on(|s| s.merged),
        ],
    },
    Group {
        name: "Number",
        icon: Icon::Percent,
        keys: "ZN",
        folds: 3,
        controls: &[
            Control::new(
                "Number Format",
                "N",
                Icon::Percent,
                Kind::Combo(Menu::NumberFormat, 92.0),
            ),
            Control::new(
                "Accounting Number Format",
                "AN",
                Icon::Currency,
                Kind::Split(|| number(codes::ACCOUNTING), Menu::Accounting),
            ),
            Control::new(
                "Percent Style",
                "P",
                Icon::Percent,
                Kind::Button(|| number(codes::PERCENT)),
            )
            .shortcut("Ctrl+Shift+%"),
            Control::new(
                "Comma Style",
                "K",
                Icon::Comma,
                Kind::Button(|| number(codes::COMMA)),
            ),
            Control::new(
                "Increase Decimal",
                "0",
                Icon::MoreDecimals,
                Kind::Button(|| format(FormatAction::Decimals(true))),
            ),
            Control::new(
                "Decrease Decimal",
                "9",
                Icon::FewerDecimals,
                Kind::Button(|| format(FormatAction::Decimals(false))),
            ),
        ],
    },
    Group {
        name: "Styles",
        icon: Icon::Styles,
        keys: "ZS",
        folds: 0,
        controls: &[
            Control::new(
                "Conditional Formatting",
                "L",
                Icon::Conditional,
                Kind::Drop(Menu::Conditional),
            )
            .labelled(),
            Control::new("Cell Styles", "J", Icon::Styles, Kind::Drop(Menu::Styles)).labelled(),
        ],
    },
    Group {
        name: "Cells",
        icon: Icon::FormatCells,
        keys: "ZE",
        folds: 2,
        controls: &[
            Control::new("Insert", "I", Icon::InsertCells, Kind::Drop(Menu::Insert)).labelled(),
            Control::new("Delete", "D", Icon::DeleteCells, Kind::Drop(Menu::Delete)).labelled(),
            Control::new("Format", "O", Icon::FormatCells, Kind::Drop(Menu::Format))
                .labelled()
                .hint("Row height, column width, hide and unhide, and the sheet."),
        ],
    },
    Group {
        name: "Editing",
        icon: Icon::Find,
        keys: "ZG",
        folds: 1,
        controls: &[
            Control::new(
                "AutoSum",
                "U",
                Icon::AutoSum,
                Kind::Split(|| act(Action::AutoSum("SUM")), Menu::AutoSum),
            )
            .labelled()
            .shortcut("Alt+="),
            Control::new("Fill", "FI", Icon::FillDown, Kind::Drop(Menu::FillCells)).labelled(),
            Control::new("Clear", "E", Icon::Clear, Kind::Drop(Menu::Clear)).labelled(),
            Control::new(
                "Sort & Filter",
                "S",
                Icon::SortFilter,
                Kind::Drop(Menu::SortFilter),
            )
            .labelled(),
            Control::new("Find & Select", "FD", Icon::Find, Kind::Drop(Menu::Find)).labelled(),
        ],
    },
];

static FORMULAS: &[Group] = &[
    Group {
        name: "Function Library",
        icon: Icon::Function,
        keys: "ZF",
        folds: 1,
        controls: &[
            Control::new(
                "AutoSum",
                "U",
                Icon::AutoSum,
                Kind::Split(|| act(Action::AutoSum("SUM")), Menu::AutoSum),
            )
            .labelled()
            .shortcut("Alt+="),
            Control::new(
                "Financial",
                "I",
                Icon::Financial,
                Kind::Drop(Menu::Functions(Category::Financial)),
            )
            .labelled()
            .while_editing(),
            Control::new(
                "Logical",
                "L",
                Icon::Logical,
                Kind::Drop(Menu::Functions(Category::Logical)),
            )
            .labelled()
            .while_editing(),
            Control::new(
                "Text",
                "T",
                Icon::TextFunctions,
                Kind::Drop(Menu::Functions(Category::Text)),
            )
            .labelled()
            .while_editing(),
            Control::new(
                "Date & Time",
                "E",
                Icon::DateTime,
                Kind::Drop(Menu::Functions(Category::DateTime)),
            )
            .labelled()
            .while_editing(),
            Control::new(
                "Lookup & Reference",
                "O",
                Icon::Lookup,
                Kind::Drop(Menu::Functions(Category::Lookup)),
            )
            .labelled()
            .while_editing(),
            Control::new(
                "Math & Trig",
                "G",
                Icon::Math,
                Kind::Drop(Menu::Functions(Category::Math)),
            )
            .labelled()
            .while_editing(),
            Control::new(
                "More Functions",
                "Q",
                Icon::MoreFunctions,
                Kind::Drop(Menu::MoreFunctions),
            )
            .labelled()
            .while_editing(),
        ],
    },
    Group {
        name: "Defined Names",
        icon: Icon::Names,
        keys: "ZN",
        folds: 0,
        controls: &[
            Control::new("Use in Formula", "S", Icon::Names, Kind::Drop(Menu::Names))
                .labelled()
                .hint("Put one of the workbook's names into the formula.")
                .while_editing(),
        ],
    },
    Group {
        name: "Formula Auditing",
        icon: Icon::ShowFormulas,
        keys: "ZA",
        folds: 0,
        controls: &[Control::new(
            "Show Formulas",
            "H",
            Icon::ShowFormulas,
            Kind::Button(|| view(ViewAction::Formulas)),
        )
        .labelled()
        .shortcut("Ctrl+`")
        .hint("Show each cell's formula instead of its value.")
        .on(|s| s.formulas)],
    },
];

static INSERT: &[Group] = &[ILLUSTRATIONS, CHARTS];

const ILLUSTRATIONS: Group = Group {
    name: "Illustrations",
    icon: Icon::Pictures,
    keys: "ZI",
    folds: 0,
    controls: &[Control::new(
        "Pictures",
        "P",
        Icon::Pictures,
        Kind::Split(|| Cmd::File(FileCmd::Pictures), Menu::Pictures),
    )
    .labelled()
    .hint("Put pictures from your computer on the sheet.")],
};

const CHARTS: Group = Group {
    name: "Charts",
    icon: Icon::ColumnChart,
    keys: "ZC",
    folds: 0,
    controls: &[
        Control::new(
            "Insert Column or Bar Chart",
            "C1",
            Icon::ColumnChart,
            Kind::Drop(Menu::ColumnChart),
        )
        .hint("Compare values of a few categories."),
        Control::new(
            "Insert Line Chart",
            "N1",
            Icon::LineChart,
            Kind::Button(|| chart(ChartAction::Insert(ChartKind::Line))),
        )
        .hint("Show how values change over time."),
        Control::new(
            "Insert Pie Chart",
            "Q",
            Icon::PieChart,
            Kind::Button(|| chart(ChartAction::Insert(ChartKind::Pie))),
        )
        .hint("Show the shares of a whole."),
        Control::new(
            "Insert Scatter Chart",
            "D",
            Icon::ScatterChart,
            Kind::Button(|| chart(ChartAction::Insert(ChartKind::Scatter))),
        )
        .hint("Show how one set of values goes with another."),
    ],
};

static CHART: &[Group] = &[
    Group {
        name: "Chart Layouts",
        icon: Icon::ChartElement,
        keys: "ZL",
        folds: 0,
        controls: &[Control::new(
            "Add Chart Element",
            "A",
            Icon::ChartElement,
            Kind::Drop(Menu::ChartElement),
        )
        .labelled()
        .hint("Show or hide the titles and the legend.")],
    },
    Group {
        name: "Data",
        icon: Icon::SelectData,
        keys: "ZD",
        folds: 0,
        controls: &[Control::new(
            "Select Data",
            "E",
            Icon::SelectData,
            Kind::Button(|| chart(ChartAction::Edit(ChartPage::Data))),
        )
        .labelled()
        .hint("Change the series: names, values, categories and order.")],
    },
];

static DATA: &[Group] = &[SORT_FILTER, DATA_TOOLS];

const DATA_TOOLS: Group = Group {
    name: "Data Tools",
    icon: Icon::Validation,
    keys: "ZT",
    folds: 0,
    controls: &[Control::new(
        "Data Validation",
        "VV",
        Icon::Validation,
        Kind::Button(|| data(DataAction::Valid(ValidAction::Open))),
    )
    .labelled()
    .hint("Choose what can be typed in the selected cells, or give them a list to pick from.")],
};

const SORT_FILTER: Group = Group {
    name: "Sort & Filter",
    icon: Icon::SortFilter,
    keys: "ZS",
    folds: 0,
    controls: &[
        Control::new(
            "Sort A to Z",
            "SA",
            Icon::SortUp,
            Kind::Button(|| data(DataAction::Sort { descending: false })),
        )
        .hint("Lowest to highest, by the active cell's column."),
        Control::new(
            "Sort Z to A",
            "SD",
            Icon::SortDown,
            Kind::Button(|| data(DataAction::Sort { descending: true })),
        )
        .hint("Highest to lowest, by the active cell's column."),
        Control::new(
            "Sort",
            "SS",
            Icon::Sort,
            Kind::Button(|| data(DataAction::CustomSort(None))),
        )
        .labelled()
        .hint("Sort by several columns, or by color."),
        Control::new(
            "Filter",
            "T",
            Icon::Filter,
            Kind::Button(|| filter(FilterAction::Toggle)),
        )
        .labelled()
        .shortcut("Ctrl+Shift+L")
        .hint("Put buttons in the header cells to choose which rows show.")
        .on(|s| s.filter),
        Control::new(
            "Clear",
            "C",
            Icon::ClearFilter,
            Kind::Button(|| filter(FilterAction::Clear)),
        )
        .labelled()
        .hint("Show every row; the filter buttons stay."),
        Control::new(
            "Reapply",
            "Y",
            Icon::Reapply,
            Kind::Button(|| filter(FilterAction::Reapply)),
        )
        .labelled()
        .shortcut("Ctrl+Alt+L")
        .hint("Filter again after cells changed."),
    ],
};

/// "Automatic" and numbers of pages.
fn pages_entries(now: u32, action: fn(u32) -> PageAction) -> Vec<Entry> {
    let key = |n: u32| char::from_digit(n, 10);
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]
        .into_iter()
        .map(|n| {
            let name = match n {
                0 => "Automatic".to_owned(),
                1 => "1 page".to_owned(),
                n => format!("{n} pages"),
            };
            Entry::new(
                name,
                if n == 0 { Some('A') } else { key(n) },
                page(action(n)),
            )
            .checked(n == now)
        })
        .chain([
            Entry::separator(),
            Entry::new("More Pages...", 'M', page(PageAction::Open(Part::Page))),
        ])
        .collect()
}

static PAGE_LAYOUT: &[Group] = &[
    Group {
        name: "Page Setup",
        icon: Icon::PageSetup,
        keys: "ZP",
        folds: 2,
        controls: &[
            Control::new("Margins", "M", Icon::Margins, Kind::Drop(Menu::Margins))
                .labelled()
                .hint("The space around the cells on paper."),
            Control::new("Orientation", "O", Icon::PageWay, Kind::Drop(Menu::PageWay))
                .labelled()
                .hint("Pages upright or on their side."),
            Control::new("Size", "SZ", Icon::Paper, Kind::Drop(Menu::Paper))
                .labelled()
                .hint("The paper pages are printed on."),
            Control::new(
                "Print Area",
                "R",
                Icon::PrintArea,
                Kind::Drop(Menu::PrintArea),
            )
            .labelled()
            .hint("Print only the cells selected now.")
            .on(|s| s.page.has_area),
            Control::new("Breaks", "B", Icon::Breaks, Kind::Drop(Menu::Breaks))
                .labelled()
                .hint("Start a page above and left of the active cell."),
            Control::new(
                "Print Titles",
                "I",
                Icon::PrintTitles,
                Kind::Button(|| page(PageAction::Open(Part::Sheet))),
            )
            .labelled()
            .hint("Rows and columns to repeat on every page."),
            Control::new(
                "Page Setup",
                "SP",
                Icon::PageSetup,
                Kind::Button(|| page(PageAction::Open(Part::Page))),
            )
            .hint("Everything about how the sheet prints, with headers and footers."),
        ],
    },
    Group {
        name: "Scale to Fit",
        icon: Icon::PagesWide,
        keys: "ZF",
        folds: 1,
        controls: &[
            Control::new("Width", "W", Icon::PagesWide, Kind::Drop(Menu::PagesWide))
                .labelled()
                .hint("Shrink the sheet to so many pages wide.")
                .on(|s| s.page.fit.0 > 0),
            Control::new("Height", "H", Icon::PagesTall, Kind::Drop(Menu::PagesTall))
                .labelled()
                .hint("Shrink the sheet to so many pages tall.")
                .on(|s| s.page.fit.1 > 0),
            Control::new("Scale", "SC", Icon::PageScale, Kind::Drop(Menu::PageScale))
                .labelled()
                .hint("Print the sheet larger or smaller.")
                .on(|s| s.page.fit == (0, 0) && s.page.scale != 100),
        ],
    },
    Group {
        name: "Sheet Options",
        icon: Icon::Gridlines,
        keys: "ZG",
        folds: 3,
        controls: &[
            Control::new(
                "Print Gridlines",
                "PG",
                Icon::Gridlines,
                Kind::Button(|| page(PageAction::Gridlines)),
            )
            .labelled()
            .hint("Print the lines between the cells.")
            .on(|s| s.page.gridlines),
            Control::new(
                "Print Headings",
                "PH",
                Icon::Headings,
                Kind::Button(|| page(PageAction::Headings)),
            )
            .labelled()
            .hint("Print the column letters and row numbers.")
            .on(|s| s.page.headings),
        ],
    },
    Group {
        name: "Print",
        icon: Icon::Print,
        keys: "ZR",
        folds: 0,
        controls: &[Control::new(
            "Print",
            "V",
            Icon::Print,
            Kind::Button(|| Cmd::File(FileCmd::Print)),
        )
        .labelled()
        .shortcut("Ctrl+P")
        .hint("See the pages, print them or export them to PDF.")],
    },
];

static VIEW: &[Group] = &[
    Group {
        name: "Show",
        icon: Icon::Gridlines,
        keys: "ZS",
        folds: 1,
        controls: &[
            Control::new(
                "Gridlines",
                "VG",
                Icon::Gridlines,
                Kind::Button(|| view(ViewAction::Gridlines)),
            )
            .labelled()
            .hint("Show the lines between the cells.")
            .on(|s| s.gridlines),
            Control::new(
                "Headings",
                "VH",
                Icon::Headings,
                Kind::Button(|| view(ViewAction::Headings)),
            )
            .labelled()
            .hint("Show the column letters and row numbers.")
            .on(|s| s.headings),
            Control::new(
                "Zeros",
                "VZ",
                Icon::Zeros,
                Kind::Button(|| view(ViewAction::Zeros)),
            )
            .labelled()
            .hint("Show a zero in cells that have zero value.")
            .on(|s| s.zeros),
        ],
    },
    Group {
        name: "Zoom",
        icon: Icon::Zoom,
        keys: "ZZ",
        folds: 2,
        controls: &[
            Control::new("Zoom", "Q", Icon::Zoom, Kind::Drop(Menu::Zoom))
                .labelled()
                .hint("Make the sheet larger or smaller. Ctrl with the mouse wheel does it too."),
            Control::new(
                "100%",
                "J",
                Icon::Zoom100,
                Kind::Button(|| view(ViewAction::Zoom(100))),
            )
            .labelled()
            .hint("Zoom the sheet to 100%."),
            Control::new(
                "Zoom to Selection",
                "G",
                Icon::ZoomSelection,
                Kind::Button(|| view(ViewAction::ZoomToSelection)),
            )
            .labelled()
            .hint("Zoom so that the selected cells fill the window."),
        ],
    },
    Group {
        name: "Window",
        icon: Icon::Freeze,
        keys: "ZW",
        folds: 0,
        controls: &[
            Control::new("Freeze Panes", "F", Icon::Freeze, Kind::Drop(Menu::Freeze))
                .labelled()
                .hint("Keep rows and columns in view while the rest of the sheet scrolls.")
                .on(|s| s.frozen),
        ],
    },
];

static HELP: &[Group] = &[Group {
    name: "Help",
    icon: Icon::WhatsNew,
    keys: "ZH",
    folds: 0,
    controls: &[
        Control::new(
            "What's New",
            "N",
            Icon::WhatsNew,
            Kind::Button(|| Cmd::Help(HelpCmd::WhatsNew)),
        )
        .labelled()
        .hint("See what changed in this version."),
        Control::new(
            "Check for Updates",
            "U",
            Icon::Update,
            Kind::Button(|| Cmd::Help(HelpCmd::CheckForUpdates)),
        )
        .labelled()
        .hint("Look for a newer version of Selegrid now."),
    ],
}];

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> MenuContext {
        let tab = |index: u32, hidden| SheetTab {
            index,
            id: index + 1,
            name: format!("Sheet{}", index + 1),
            color: None,
            hidden,
        };
        MenuContext {
            styles: vec!["Good".to_owned()],
            tabs: vec![tab(0, false), tab(1, true), tab(2, false)],
            names: vec!["Rate".to_owned()],
            state: RibbonState {
                chart: Some(ChartState {
                    across: Some(false),
                    ..ChartState::default()
                }),
                ..RibbonState::default()
            },
            ..MenuContext::default()
        }
    }

    fn check_menu(path: &str, entries: &[Entry]) {
        let mut keys: Vec<char> = entries.iter().filter_map(|e| e.key).collect();
        let count = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), count, "{path}: a key tip is used twice");
        assert!(!entries.is_empty(), "{path} is empty");
        for e in entries {
            if let Does::Sub(sub) = &e.does {
                check_menu(&format!("{path} > {}", e.label), sub);
            }
        }
    }

    #[test]
    fn menus_have_entries_and_unique_keys() {
        for (tab, name, _) in TabId::every() {
            for control in tab.groups().iter().flat_map(|g| g.controls) {
                if let Some(menu) = control.menu() {
                    check_menu(
                        &format!("{name} > {}", control.label),
                        &menu.entries(&context()),
                    );
                }
            }
        }
    }

    #[test]
    fn key_tips_are_prefix_free() {
        let check = |what: &str, keys: &[&str]| {
            for (i, a) in keys.iter().enumerate() {
                assert!(!a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric()));
                for (j, b) in keys.iter().enumerate() {
                    assert!(i == j || !b.starts_with(a), "{what}: {a} hides {b}");
                }
            }
        };
        let mut top: Vec<&str> = TabId::every().map(|t| t.2).collect();
        top.push(FILE_KEYS);
        top.extend(QUICK.iter().map(|q| q.keys));
        check("tabs", &top);
        for (tab, name, _) in TabId::every() {
            let mut keys: Vec<&str> = tab
                .groups()
                .iter()
                .flat_map(|g| g.controls)
                .map(|c| c.keys)
                .collect();
            keys.extend(tab.groups().iter().map(|g| g.keys));
            keys.push(OVERFLOW_KEYS);
            check(name, &keys);
        }
    }

    /// The menu entry `keys` reaches, as in "HBA".
    fn at(keys: &str) -> String {
        let tab = TabId::every().find_map(|(t, _, k)| keys.strip_prefix(k).map(|rest| (t, rest)));
        let Some((tab, rest)) = tab else {
            panic!("no tab for {keys}");
        };
        let found = tab
            .groups()
            .iter()
            .flat_map(|g| g.controls)
            .find_map(|c| rest.strip_prefix(c.keys).map(|rest| (c, rest)));
        let Some((control, rest)) = found else {
            panic!("no control for {keys}");
        };
        let mut label = control.label.to_owned();
        let mut entries = control
            .menu()
            .map(|m| m.entries(&context()))
            .unwrap_or_default();
        for k in rest.chars() {
            let Some(entry) = entries.into_iter().find(|e| e.key == Some(k)) else {
                panic!("no entry {k} for {keys}");
            };
            label = entry.label;
            entries = match entry.does {
                Does::Sub(sub) => sub,
                _ => Vec::new(),
            };
        }
        label
    }

    #[test]
    fn excels_alt_sequences_reach_their_commands() {
        for (keys, label) in [
            ("NPOD", "This Device..."),
            ("NC1C", "Clustered Column"),
            ("NC1B", "Clustered Bar"),
            ("NN1", "Insert Line Chart"),
            ("NQ", "Insert Pie Chart"),
            ("ND", "Insert Scatter Chart"),
            ("JCACA", "Above Chart"),
            ("JCAAH", "Primary Horizontal"),
            ("JCALR", "Right"),
            ("JCE", "Select Data"),
            ("HBA", "All Borders"),
            ("HBN", "No Border"),
            ("HBS", "Outside Borders"),
            ("HVV", "Values"),
            ("HVT", "Transpose"),
            ("HFP", "Format Painter"),
            ("H1", "Bold"),
            ("H2", "Italic"),
            ("H3U", "Underline"),
            ("HHN", "No Fill"),
            ("HAC", "Center"),
            ("HAM", "Middle Align"),
            ("HW", "Wrap Text"),
            ("HMC", "Merge & Center"),
            ("HMU", "Unmerge Cells"),
            ("HP", "Percent Style"),
            ("HK", "Comma Style"),
            ("H0", "Increase Decimal"),
            ("H9", "Decrease Decimal"),
            ("HIR", "Insert Sheet Rows"),
            ("HIC", "Insert Sheet Columns"),
            ("HIS", "Insert Sheet"),
            ("HDR", "Delete Sheet Rows"),
            ("HDS", "Delete Sheet"),
            ("HOI", "AutoFit Column Width"),
            ("HOH", "Row Height..."),
            ("HOW", "Column Width..."),
            ("HOUR", "Hide Rows"),
            ("HOR", "Rename Sheet"),
            ("HUS", "Sum"),
            ("HFID", "Down"),
            ("HEA", "Clear All"),
            ("HEF", "Clear Formats"),
            ("HFDG", "Go To..."),
            ("HSS", "Sort A to Z"),
            ("HSO", "Sort Z to A"),
            ("HSU", "Custom Sort..."),
            ("ASA", "Sort A to Z"),
            ("ASD", "Sort Z to A"),
            ("ASS", "Sort"),
            ("HLHG", "Greater Than..."),
            ("HLHD", "Duplicate Values..."),
            ("HLTP", "Top 10%..."),
            ("HLTV", "Below Average..."),
            ("HLDM", "More Rules..."),
            ("HLN", "New Rule..."),
            ("HLCE", "Clear Rules from Entire Sheet"),
            ("HLR", "Manage Rules..."),
            ("HSF", "Filter"),
            ("HSC", "Clear"),
            ("HSY", "Reapply"),
            ("AT", "Filter"),
            ("AC", "Clear"),
            ("AY", "Reapply"),
            ("AVV", "Data Validation"),
            ("WFF", "Freeze Panes"),
            ("PMN", "Normal (0.7 in sides, 0.75 in top and bottom)"),
            ("POL", "Landscape"),
            ("PRS", "Set Print Area"),
            ("PBI", "Insert Page Break"),
            ("PI", "Print Titles"),
            ("PSP", "Page Setup"),
            ("PW1", "1 page"),
            ("WVG", "Gridlines"),
            ("WVH", "Headings"),
            ("WQ", "Zoom"),
            ("WJ", "100%"),
            ("WG", "Zoom to Selection"),
            ("MH", "Show Formulas"),
            ("WFR", "Freeze Top Row"),
            ("WFC", "Freeze First Column"),
            ("MUS", "Sum"),
        ] {
            assert_eq!(at(keys), label, "Alt+{keys}");
        }
    }

    #[test]
    fn sheets_move_past_hidden_ones() {
        let entries = format_entries(&context());
        let right = entries.iter().find(|e| e.label == "Move Sheet Right");
        assert_eq!(
            right.map(|e| &e.does),
            Some(&Does::Run(Cmd::Send(Input::Sheet(SheetAction::Move {
                from: 0,
                to: 2
            }))))
        );
        let left = entries.iter().find(|e| e.label == "Move Sheet Left");
        assert!(left.is_some_and(|e| e.disabled));
    }
}
