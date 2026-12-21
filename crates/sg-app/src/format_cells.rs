//! What the Format Cells window (Ctrl+1) holds: the active cell's format,
//! and what was changed. OK changes only that, on every selected cell, so a
//! selection of several formats keeps what wasn't touched, as in Excel.
//! Plain Rust, tested without a window.

use std::mem::discriminant;

use sg_calc::style::numfmt::NumberFormat;
use sg_calc::style::{CellLook, Color, Edge, FormatChange, HAlign, LineStyle, VAlign, VertAlign};
use sg_core::format::{BlockBorders, codes};

use crate::data::Dialog;
use crate::document::APP_NAME;
use crate::formatting::{FormatAction, MAX_INDENT};
use crate::model::GridModel;

/// The window's pages, in Excel's order (there is no sheet protection yet,
/// so no page for it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatPage {
    Number,
    Alignment,
    Font,
    Border,
    Fill,
}

impl FormatPage {
    pub const ALL: [(&'static str, FormatPage); 5] = [
        ("Number", FormatPage::Number),
        ("Alignment", FormatPage::Alignment),
        ("Font", FormatPage::Font),
        ("Border", FormatPage::Border),
        ("Fill", FormatPage::Fill),
    ];
}

/// Excel's categories of number formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    General,
    Number,
    Currency,
    Accounting,
    Date,
    Time,
    Percentage,
    Fraction,
    Scientific,
    Text,
    Custom,
}

impl Category {
    pub const ALL: [(Category, &'static str); 11] = [
        (Category::General, "General"),
        (Category::Number, "Number"),
        (Category::Currency, "Currency"),
        (Category::Accounting, "Accounting"),
        (Category::Date, "Date"),
        (Category::Time, "Time"),
        (Category::Percentage, "Percentage"),
        (Category::Fraction, "Fraction"),
        (Category::Scientific, "Scientific"),
        (Category::Text, "Text"),
        (Category::Custom, "Custom"),
    ];

    pub fn has_decimals(self) -> bool {
        matches!(
            self,
            Category::Number
                | Category::Currency
                | Category::Accounting
                | Category::Percentage
                | Category::Scientific
        )
    }

    /// The formats to choose from, for those that are lists.
    pub fn types(self) -> &'static [&'static str] {
        match self {
            Category::Date => &[
                "m/d/yyyy",
                "[$-x-sysdate]dddd, mmmm d, yyyy",
                "yyyy-mm-dd",
                "m/d",
                "m/d/yy",
                "mm/dd/yy",
                "d-mmm",
                "d-mmm-yy",
                "dd-mmm-yy",
                "mmm-yy",
                "mmmm-yy",
                "mmmm d, yyyy",
                "d mmmm yyyy",
                "dd/mm/yyyy",
                "m/d/yy h:mm AM/PM",
                "m/d/yy h:mm",
            ],
            Category::Time => &[
                "[$-x-systime]h:mm:ss AM/PM",
                "h:mm",
                "h:mm AM/PM",
                "h:mm:ss",
                "h:mm:ss AM/PM",
                "mm:ss.0",
                "[h]:mm:ss",
            ],
            Category::Fraction => &[
                "# ?/?",
                "# ??/??",
                "# ???/???",
                "# ?/2",
                "# ?/4",
                "# ?/8",
                "# ??/16",
                "# ?/10",
                "# ??/100",
            ],
            Category::Custom => &[
                "General",
                "0",
                "0.00",
                "#,##0",
                "#,##0.00",
                "#,##0_);(#,##0)",
                "#,##0_);[Red](#,##0)",
                "#,##0.00_);(#,##0.00)",
                "#,##0.00_);[Red](#,##0.00)",
                "0%",
                "0.00%",
                "0.00E+00",
                "##0.0E+0",
                "# ?/?",
                "# ??/??",
                "m/d/yyyy",
                "d-mmm-yy",
                "h:mm AM/PM",
                "h:mm:ss",
                "[h]:mm:ss",
                "@",
            ],
            _ => &[],
        }
    }
}

/// How negative numbers show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Negative {
    #[default]
    Minus,
    Red,
    Brackets,
    RedBrackets,
}

impl Negative {
    pub const ALL: [(Negative, &'static str); 4] = [
        (Negative::Minus, "-1,234.10"),
        (Negative::Red, "1,234.10 in red"),
        (Negative::Brackets, "(1,234.10)"),
        (Negative::RedBrackets, "(1,234.10) in red"),
    ];
}

/// The signs the Currency and Accounting categories offer.
pub const SYMBOLS: [&str; 8] = ["None", "$", "€", "£", "¥", "Rp", "USD", "EUR"];

/// The choices that make a number format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NumberChoice {
    pub category: Category,
    pub decimals: u32,
    pub thousands: bool,
    pub negative: Negative,
    /// An index of [`SYMBOLS`].
    pub symbol: usize,
}

impl NumberChoice {
    /// The choices `code` was made with, or Custom.
    pub fn of(code: &str) -> Self {
        let custom = NumberChoice {
            category: Category::Custom,
            decimals: 2,
            thousands: false,
            negative: Negative::Minus,
            symbol: 1,
        };
        for (category, _) in Category::ALL {
            let one = NumberChoice { category, ..custom };
            if category == Category::Custom {
                break;
            }
            if category.types().contains(&code) || one.code().as_deref() == Some(code) {
                return one;
            }
            if !category.has_decimals() {
                continue;
            }
            for decimals in 0..=10 {
                for thousands in [false, true] {
                    for (negative, _) in Negative::ALL {
                        for symbol in 0..SYMBOLS.len() {
                            let one = NumberChoice {
                                category,
                                decimals,
                                thousands,
                                negative,
                                symbol,
                            };
                            if one.code().as_deref() == Some(code) {
                                return one;
                            }
                        }
                    }
                }
            }
        }
        custom
    }

    /// The format code, for the categories that aren't lists.
    pub fn code(self) -> Option<String> {
        let places = self.decimals.min(30) as usize;
        let decimals = match places {
            0 => String::new(),
            n => format!(".{}", "0".repeat(n)),
        };
        let sign = match SYMBOLS.get(self.symbol).copied() {
            None | Some("None") => String::new(),
            Some(s) if s.chars().count() > 1 => format!("\"{s} \""),
            Some(s) => format!("\"{s}\""),
        };
        let negatives = |n: &str| match self.negative {
            Negative::Minus => n.to_owned(),
            Negative::Red => format!("{n};[Red]{n}"),
            Negative::Brackets => format!("{n}_);({n})"),
            Negative::RedBrackets => format!("{n}_);[Red]({n})"),
        };
        Some(match self.category {
            Category::General => codes::GENERAL.to_owned(),
            Category::Text => codes::TEXT.to_owned(),
            Category::Number => {
                let whole = if self.thousands { "#,##0" } else { "0" };
                negatives(&format!("{whole}{decimals}"))
            }
            Category::Currency => negatives(&format!("{sign}#,##0{decimals}")),
            Category::Accounting => {
                let n = format!("{sign}* #,##0{decimals}_)");
                let minus = format!("{sign}* \\(#,##0{decimals}\\)");
                let zero = format!("{sign}* \"-\"{}_)", "?".repeat(places));
                format!("_({n};_({minus};_({zero};_(@_)")
            }
            Category::Percentage => format!("0{decimals}%"),
            Category::Scientific => format!("0{decimals}E+00"),
            Category::Date | Category::Time | Category::Fraction | Category::Custom => return None,
        })
    }
}

/// A line of the Border page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Top,
    Horizontal,
    Bottom,
    Left,
    Vertical,
    Right,
}

impl Side {
    pub const ALL: [(Side, &'static str); 6] = [
        (Side::Top, "Top"),
        (Side::Horizontal, "Between rows"),
        (Side::Bottom, "Bottom"),
        (Side::Left, "Left"),
        (Side::Vertical, "Between columns"),
        (Side::Right, "Right"),
    ];

    fn of(self, b: &mut BlockBorders) -> &mut Option<Edge> {
        match self {
            Side::Top => &mut b.top,
            Side::Horizontal => &mut b.horizontal,
            Side::Bottom => &mut b.bottom,
            Side::Left => &mut b.left,
            Side::Vertical => &mut b.vertical,
            Side::Right => &mut b.right,
        }
    }
}

/// The line styles the Border page offers.
pub const LINES: [(LineStyle, &str); 13] = [
    (LineStyle::Thin, "Thin"),
    (LineStyle::Hair, "Hair"),
    (LineStyle::Dotted, "Dotted"),
    (LineStyle::Dashed, "Dashed"),
    (LineStyle::DashDot, "Dash dot"),
    (LineStyle::DashDotDot, "Dash dot dot"),
    (LineStyle::Medium, "Medium"),
    (LineStyle::MediumDashed, "Medium dashed"),
    (LineStyle::MediumDashDot, "Medium dash dot"),
    (LineStyle::MediumDashDotDot, "Medium dash dot dot"),
    (LineStyle::SlantDashDot, "Slanted dash dot"),
    (LineStyle::Thick, "Thick"),
    (LineStyle::Double, "Double"),
];

/// What the window holds.
#[derive(Debug, Clone, PartialEq)]
pub struct FormatDraft {
    pub page: FormatPage,
    /// The active cell's format when the window opened.
    start: CellLook,
    /// What was changed, each kind once.
    changes: Vec<FormatChange>,
    /// The sides changed on the Border page.
    pub borders: BlockBorders,
    /// The active cell's sides, as shown until changed.
    now: BlockBorders,
    pub line: LineStyle,
    pub line_color: Option<Color>,
    pub number: NumberChoice,
    /// What the sample shows: the active cell's number, or its text.
    sample: Result<f64, String>,
    /// The boxes typed in.
    pub code: String,
    pub decimals: String,
    pub size: String,
    pub indent: String,
    /// Degrees, up positive.
    pub degrees: String,
}

impl FormatDraft {
    pub fn new(page: FormatPage, start: CellLook, sample: Result<f64, String>) -> Self {
        let number = NumberChoice::of(&start.number_format_code);
        let edge = |i: usize| {
            let (style, rgb) = start.edges[i];
            (style != LineStyle::None).then(|| Edge {
                style,
                color: Some(Color::rgb(rgb)),
            })
        };
        let degrees = match start.alignment.rotation {
            r @ 0..=90 => i64::from(r),
            r @ 91..=180 => 90 - i64::from(r),
            _ => 0,
        };
        FormatDraft {
            page,
            now: BlockBorders {
                left: edge(0),
                top: edge(1),
                right: edge(2),
                bottom: edge(3),
                ..BlockBorders::default()
            },
            borders: BlockBorders::default(),
            line: LineStyle::Thin,
            line_color: None,
            number,
            sample,
            code: start.number_format_code.clone(),
            decimals: number.decimals.to_string(),
            size: start.font.size.to_string(),
            indent: start.alignment.indent.to_string(),
            degrees: degrees.to_string(),
            changes: Vec::new(),
            start,
        }
    }

    /// Takes a change, instead of one of its kind.
    pub fn set(&mut self, change: FormatChange) {
        self.changes
            .retain(|c| discriminant(c) != discriminant(&change));
        self.changes.push(change);
    }

    /// What the window shows: the start with the changes.
    pub fn look(&self) -> CellLook {
        let mut look = self.start.clone();
        for change in &self.changes {
            match change {
                FormatChange::FontName(name) => look.font.name.clone_from(name),
                FormatChange::FontSize(size) => look.font.size = *size,
                FormatChange::Bold(on) => look.font.bold = *on,
                FormatChange::Italic(on) => look.font.italic = *on,
                FormatChange::Underline(u) => look.font.underline = *u,
                FormatChange::Strike(on) => look.font.strike = *on,
                FormatChange::VertAlign(v) => look.font.vert_align = *v,
                FormatChange::FontColor(c) => look.font.color = Some(*c),
                FormatChange::HAlign(h) => look.alignment.horizontal = *h,
                FormatChange::VAlign(v) => look.alignment.vertical = *v,
                FormatChange::Wrap(on) => look.alignment.wrap = *on,
                FormatChange::Shrink(on) => look.alignment.shrink = *on,
                _ => {}
            }
        }
        look
    }

    /// The fill as it would be.
    pub fn fill(&self) -> Option<Color> {
        let changed = self.changes.iter().find_map(|c| match c {
            FormatChange::Fill(color) => Some(*color),
            _ => None,
        });
        changed.unwrap_or(self.start.fill.map(Color::rgb))
    }

    pub fn font_color(&self) -> Option<Color> {
        self.look().font.color.filter(|c| *c != Color::Auto)
    }

    /// A category picked in the list.
    pub fn pick_category(&mut self, category: Category) {
        if category == self.number.category {
            return;
        }
        self.number.category = category;
        match self.number.code() {
            Some(_) => self.numbers_changed(),
            // A list starts at its first; Custom at the code there is.
            None if category == Category::Custom => {}
            None => {
                if let Some(first) = category.types().first() {
                    self.set_code(first);
                }
            }
        }
    }

    /// The choices make a new code.
    pub fn numbers_changed(&mut self) {
        if let Some(code) = self.number.code() {
            self.set_code(&code);
        }
    }

    pub fn set_code(&mut self, code: &str) {
        code.clone_into(&mut self.code);
        self.set(FormatChange::NumberFormat(code.to_owned()));
    }

    pub fn type_decimals(&mut self, text: &str) {
        text.clone_into(&mut self.decimals);
        if let Ok(n) = text.trim().parse::<u32>() {
            self.number.decimals = n.min(30);
            self.numbers_changed();
        }
    }

    /// How the active cell would show.
    pub fn sample(&self) -> String {
        let format = NumberFormat::parse(&self.code);
        match &self.sample {
            Ok(number) => format.format_number(*number).text,
            Err(text) => format
                .format_text(text)
                .map_or_else(|| text.clone(), |f| f.text),
        }
    }

    /// The side as the page shows it.
    pub fn edge(&self, side: Side) -> Option<Edge> {
        let (mut set, mut now) = (self.borders, self.now);
        side.of(&mut set)
            .or(*side.of(&mut now))
            .filter(|e| !e.is_none())
    }

    pub fn set_side(&mut self, side: Side, on: bool) {
        let style = if on { self.line } else { LineStyle::None };
        let color = self.line_color.filter(|_| on);
        *side.of(&mut self.borders) = Some(Edge { style, color });
    }

    /// A click on a side: draws it with the chosen line, or takes it away
    /// when it has that line already.
    pub fn flip_side(&mut self, side: Side) {
        let same = self
            .edge(side)
            .is_some_and(|e| e.style == self.line && e.color == self.line_color);
        self.set_side(side, !same);
    }

    /// What OK does, or what is wrong.
    pub fn apply(&self) -> Result<FormatAction, String> {
        let mut draft = self.clone();
        let number = |text: &str| text.trim().replace(',', ".").parse::<f64>().ok();
        let size = number(&self.size)
            .filter(|s| (1.0..=409.0).contains(s))
            .ok_or("Font size must be between 1 and 409 points.")?;
        if (size - self.start.font.size).abs() > 0.001 {
            draft.set(FormatChange::FontSize((size * 2.0).round() / 2.0));
        }
        if self.look().font.name.trim().is_empty() {
            return Err("Type a font's name.".to_owned());
        }
        let degrees = number(&self.degrees)
            .filter(|d| (-90.0..=90.0).contains(d))
            .ok_or("The orientation must be between -90 and 90 degrees.")?
            .round();
        let rotation = if degrees < 0.0 {
            (90.0 - degrees) as u32
        } else {
            degrees as u32
        };
        // Stacked text stays stacked unless an angle is typed.
        let stacked = self.start.alignment.rotation > 180 && rotation == 0;
        if rotation != self.start.alignment.rotation && !stacked {
            draft.set(FormatChange::Rotation(rotation));
        }
        let indent = number(&self.indent)
            .filter(|i| (0.0..=f64::from(MAX_INDENT)).contains(i))
            .ok_or_else(|| format!("The indent must be between 0 and {MAX_INDENT}."))?
            .round() as u32;
        // Last, for it depends on the alignment.
        let aligned = self
            .changes
            .iter()
            .any(|c| matches!(c, FormatChange::HAlign(_)));
        if indent != self.start.alignment.indent || (aligned && indent > 0) {
            draft.set(FormatChange::Indent(indent));
        }
        for change in &draft.changes {
            if let FormatChange::NumberFormat(code) = change {
                NumberFormat::check(code).map_err(|_| {
                    format!("{APP_NAME} cannot use the number format you typed: {code}")
                })?;
            }
        }
        Ok(FormatAction::Cells {
            changes: draft.changes,
            borders: draft.borders,
        })
    }
}

/// The names of the alignments, as Excel lists them.
pub const ACROSS: [(HAlign, &str); 8] = [
    (HAlign::General, "General"),
    (HAlign::Left, "Left (Indent)"),
    (HAlign::Center, "Center"),
    (HAlign::Right, "Right (Indent)"),
    (HAlign::Fill, "Fill"),
    (HAlign::Justify, "Justify"),
    (HAlign::CenterContinuous, "Center Across Selection"),
    (HAlign::Distributed, "Distributed (Indent)"),
];

pub const DOWN: [(VAlign, &str); 5] = [
    (VAlign::Top, "Top"),
    (VAlign::Center, "Center"),
    (VAlign::Bottom, "Bottom"),
    (VAlign::Justify, "Justify"),
    (VAlign::Distributed, "Distributed"),
];

/// Superscript and subscript are one choice: one takes the other's place.
pub fn flip_script(now: VertAlign, what: VertAlign) -> FormatChange {
    FormatChange::VertAlign(if now == what {
        VertAlign::Baseline
    } else {
        what
    })
}

impl GridModel {
    pub(crate) fn open_format_window(&mut self, page: FormatPage) {
        if self.workbook.is_calculating() {
            return;
        }
        let a = self.selection.active();
        let engine = self.workbook.engine();
        let sample = engine.number_at(self.sheet, a.row, a.col).ok_or_else(|| {
            engine
                .display_value(self.sheet, a.row, a.col)
                .unwrap_or_default()
        });
        let draft = FormatDraft::new(page, self.active_look(), sample);
        self.dialog = Some(Dialog::Format(Box::new(draft)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> FormatDraft {
        let look = sg_calc::style::StyleBook::default().look(0);
        FormatDraft::new(FormatPage::Number, look, Ok(-1234.5))
    }

    #[test]
    fn choices_make_excels_codes_and_are_read_back() {
        let choice = |category, decimals, thousands, negative, symbol| NumberChoice {
            category,
            decimals,
            thousands,
            negative,
            symbol,
        };
        use Category::{Accounting, Currency, Number, Percentage, Scientific};
        let cases = [
            (choice(Number, 2, true, Negative::Minus, 0), "#,##0.00"),
            (choice(Number, 0, false, Negative::Red, 0), "0;[Red]0"),
            (
                choice(Currency, 2, false, Negative::Brackets, 1),
                codes::CURRENCY_SHORTCUT,
            ),
            (
                choice(Accounting, 2, false, Negative::Minus, 1),
                codes::ACCOUNTING,
            ),
            (choice(Percentage, 1, false, Negative::Minus, 0), "0.0%"),
            (choice(Scientific, 2, false, Negative::Minus, 0), "0.00E+00"),
        ];
        for (choice, code) in cases {
            assert_eq!(choice.code().as_deref(), Some(code));
            assert_eq!(NumberChoice::of(code).category, choice.category, "{code}");
            assert_eq!(NumberChoice::of(code).decimals, choice.decimals, "{code}");
        }
        assert_eq!(NumberChoice::of("d-mmm-yy").category, Category::Date);
        assert_eq!(NumberChoice::of("0.0 \"kg\"").category, Category::Custom);
        for (category, _) in Category::ALL {
            for code in category.types() {
                assert_eq!(NumberFormat::check(code), Ok(()), "{code}");
            }
        }
    }

    #[test]
    fn ok_changes_only_what_was_touched() {
        let mut d = draft();
        let nothing = FormatAction::Cells {
            changes: Vec::new(),
            borders: BlockBorders::default(),
        };
        assert_eq!(d.apply(), Ok(nothing));
        d.pick_category(Category::Number);
        d.type_decimals("1");
        assert_eq!(d.sample(), "-1234.5");
        d.degrees = "-45".to_owned();
        d.indent = "2".to_owned();
        d.flip_side(Side::Top);
        let Ok(FormatAction::Cells { changes, borders }) = d.apply() else {
            panic!("it must apply");
        };
        assert_eq!(
            changes,
            [
                FormatChange::NumberFormat("0.0".to_owned()),
                FormatChange::Rotation(135),
                FormatChange::Indent(2)
            ]
        );
        assert_eq!(borders.top.map(|e| e.style), Some(LineStyle::Thin));
        assert_eq!(borders.left, None);
        d.size = "500".to_owned();
        assert!(d.apply().is_err());
    }

    #[test]
    fn a_side_clicked_twice_goes() {
        let mut d = draft();
        d.line = LineStyle::Thick;
        d.flip_side(Side::Left);
        assert_eq!(d.edge(Side::Left).map(|e| e.style), Some(LineStyle::Thick));
        d.flip_side(Side::Left);
        assert_eq!(d.edge(Side::Left), None);
        assert!(d.borders.left.is_some_and(|e| e.is_none()));
    }
}
