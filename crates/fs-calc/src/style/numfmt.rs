//! Excel's number formats (`#,##0.00`, `0%`, `m/d/yyyy`, `_($* #,##0_)`,
//! `# ?/?`, `[h]:mm:ss`, `[Red][<0]…`), as Excel shows them in en-US.
//!
//! Our own rather than IronCalc's formatter, which gets fractions, `@` on
//! numbers, `mm:ss.0`, half-way rounding (`0.25` as `0.0` gives `0.2`) and
//! serials before 1900-01-01 wrong (`engine-gaps.md` #5). A code is parsed
//! once ([`NumberFormat::parse`]) and applied many times.
//!
//! What a cell shows can depend on its width: `*x` repeats `x` to fill it
//! ([`Formatted::fill`]) and a number that doesn't fit shows `#`s
//! ([`Formatted::hashes`] when even the format can't show it); the grid
//! does both.

use std::fmt::Write as _;

/// A value as a number format shows it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Formatted {
    pub text: String,
    /// The color the format asks for (`[Red]`).
    pub color: Option<FormatColor>,
    /// `*x`: repeat `x` at this byte offset of `text` to fill the cell.
    pub fill: Option<(usize, char)>,
    /// The value can't be shown with this format (a negative date): the
    /// cell shows `#`s.
    pub hashes: bool,
}

/// A color named in a format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatColor {
    /// 0xRRGGBB.
    Rgb(u32),
    /// `[ColorN]`: entry N - 1 + 8 of the workbook's indexed palette.
    Indexed(u32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Cmp {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
}

impl Cmp {
    fn test(self, a: f64, b: f64) -> bool {
        match self {
            Cmp::Lt => a < b,
            Cmp::Le => a <= b,
            Cmp::Gt => a > b,
            Cmp::Ge => a >= b,
            Cmp::Eq => a == b,
            Cmp::Ne => a != b,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DatePart {
    Year(u8),
    Month(u8),
    Minute(u8),
    /// `m` not decided yet (month or minute).
    MonthOrMinute(u8),
    Day(u8),
    Hour(u8),
    Second(u8),
    /// Digits of a second after the point.
    SubSecond(u8),
    /// `AM/PM` (upper case?) or `A/P`.
    AmPm {
        long: bool,
        upper: bool,
    },
    ElapsedHours(u8),
    ElapsedMinutes(u8),
    ElapsedSeconds(u8),
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Lit(String),
    /// `0`, `#` or `?`.
    Digit(u8),
    Point,
    Comma,
    Percent,
    /// `E+`/`E-` (`plus`: always show the sign), upper case?
    Exp {
        plus: bool,
        upper: bool,
    },
    Slash,
    Fill(char),
    At,
    General,
    Date(DatePart),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    General,
    Number,
    Date,
    Text,
}

#[derive(Debug, Clone, PartialEq)]
struct Section {
    condition: Option<(Cmp, f64)>,
    color: Option<FormatColor>,
    kind: Kind,
    toks: Vec<Tok>,
}

/// A parsed number format.
#[derive(Debug, Clone, PartialEq)]
pub struct NumberFormat {
    sections: Vec<Section>,
}

impl Default for NumberFormat {
    fn default() -> Self {
        NumberFormat::parse("General")
    }
}

fn named_color(name: &str) -> Option<FormatColor> {
    let rgb = match name.to_ascii_lowercase().as_str() {
        "black" => 0x000000,
        "blue" => 0x0000FF,
        "cyan" => 0x00FFFF,
        "green" => 0x00FF00,
        "magenta" => 0xFF00FF,
        "red" => 0xFF0000,
        "white" => 0xFFFFFF,
        "yellow" => 0xFFFF00,
        lower => {
            let n: u32 = lower.strip_prefix("color")?.trim().parse().ok()?;
            return (1..=56).contains(&n).then_some(FormatColor::Indexed(n + 7));
        }
    };
    Some(FormatColor::Rgb(rgb))
}

fn condition(text: &str) -> Option<(Cmp, f64)> {
    let (cmp, rest) = if let Some(r) = text.strip_prefix("<=") {
        (Cmp::Le, r)
    } else if let Some(r) = text.strip_prefix(">=") {
        (Cmp::Ge, r)
    } else if let Some(r) = text.strip_prefix("<>") {
        (Cmp::Ne, r)
    } else if let Some(r) = text.strip_prefix('<') {
        (Cmp::Lt, r)
    } else if let Some(r) = text.strip_prefix('>') {
        (Cmp::Gt, r)
    } else {
        let r = text.strip_prefix('=')?;
        (Cmp::Eq, r)
    };
    let value: f64 = rest.trim().parse().ok()?;
    value.is_finite().then_some((cmp, value))
}

/// Splits a code into sections at `;` outside quotes and brackets.
fn split_sections(code: &str) -> Vec<String> {
    let mut sections = vec![String::new()];
    let mut chars = code.chars();
    let mut quoted = false;
    let mut bracket = false;
    while let Some(c) = chars.next() {
        let Some(current) = sections.last_mut() else {
            break;
        };
        match c {
            '"' if !bracket => {
                quoted = !quoted;
                current.push(c);
            }
            '\\' | '_' | '*' if !quoted && !bracket => {
                current.push(c);
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            '[' if !quoted => {
                bracket = true;
                current.push(c);
            }
            ']' if !quoted => {
                bracket = false;
                current.push(c);
            }
            ';' if !quoted && !bracket => sections.push(String::new()),
            _ => current.push(c),
        }
    }
    sections
}

fn push_lit(toks: &mut Vec<Tok>, s: &str) {
    if let Some(Tok::Lit(last)) = toks.last_mut() {
        last.push_str(s);
    } else {
        toks.push(Tok::Lit(s.to_owned()));
    }
}

fn run_len(chars: &[char], i: usize, lower: char) -> usize {
    chars[i..]
        .iter()
        .take_while(|c| c.to_ascii_lowercase() == lower)
        .count()
}

fn clamp_u8(n: usize) -> u8 {
    u8::try_from(n).unwrap_or(u8::MAX)
}

fn parse_section(text: &str) -> Section {
    let chars: Vec<char> = text.chars().collect();
    let mut toks: Vec<Tok> = Vec::new();
    let mut condition_found = None;
    let mut color = None;
    let mut i = 0;
    let mut buf = [0u8; 4];
    while i < chars.len() {
        let c = chars[i];
        match c {
            '"' => {
                let end = chars[i + 1..]
                    .iter()
                    .position(|&c| c == '"')
                    .map_or(chars.len(), |p| i + 1 + p);
                let s: String = chars[i + 1..end].iter().collect();
                push_lit(&mut toks, &s);
                i = end + 1;
            }
            '\\' => {
                if let Some(&n) = chars.get(i + 1) {
                    push_lit(&mut toks, n.encode_utf8(&mut buf));
                }
                i += 2;
            }
            '_' => {
                // The width of the next character: a space.
                push_lit(&mut toks, " ");
                i += 2;
            }
            '*' => {
                if let Some(&n) = chars.get(i + 1)
                    && !toks.iter().any(|t| matches!(t, Tok::Fill(_)))
                {
                    toks.push(Tok::Fill(n));
                }
                i += 2;
            }
            '[' => {
                let end = chars[i + 1..]
                    .iter()
                    .position(|&c| c == ']')
                    .map_or(chars.len(), |p| i + 1 + p);
                let inner: String = chars[i + 1..end].iter().collect();
                i = end + 1;
                let lower = inner.to_ascii_lowercase();
                if let Some(cond) = condition(&inner) {
                    condition_found = Some(cond);
                } else if let Some(col) = named_color(&inner) {
                    color = Some(col);
                } else if let Some(rest) = inner.strip_prefix('$') {
                    // [$€-409]: a currency symbol and a locale.
                    let symbol = rest.split('-').next().unwrap_or("");
                    push_lit(&mut toks, symbol);
                } else if !lower.is_empty() && lower.chars().all(|c| c == 'h') {
                    toks.push(Tok::Date(DatePart::ElapsedHours(clamp_u8(lower.len()))));
                } else if !lower.is_empty() && lower.chars().all(|c| c == 'm') {
                    toks.push(Tok::Date(DatePart::ElapsedMinutes(clamp_u8(lower.len()))));
                } else if !lower.is_empty() && lower.chars().all(|c| c == 's') {
                    toks.push(Tok::Date(DatePart::ElapsedSeconds(clamp_u8(lower.len()))));
                }
                // Anything else ([DBNum1], [natural]…) shows nothing.
            }
            '0' | '#' | '?' => {
                toks.push(Tok::Digit(c as u8));
                i += 1;
            }
            '.' => {
                // After seconds: fractions of a second.
                let after_seconds = toks.iter().rev().find_map(|t| match t {
                    Tok::Date(DatePart::Second(_) | DatePart::ElapsedSeconds(_)) => Some(true),
                    Tok::Lit(_) => None,
                    _ => Some(false),
                }) == Some(true);
                let zeros = chars[i + 1..].iter().take_while(|&&c| c == '0').count();
                if after_seconds && zeros > 0 {
                    toks.push(Tok::Date(DatePart::SubSecond(clamp_u8(zeros.min(3)))));
                    i += 1 + zeros;
                } else {
                    toks.push(Tok::Point);
                    i += 1;
                }
            }
            ',' => {
                toks.push(Tok::Comma);
                i += 1;
            }
            '%' => {
                toks.push(Tok::Percent);
                i += 1;
            }
            '@' => {
                toks.push(Tok::At);
                i += 1;
            }
            '/' => {
                toks.push(Tok::Slash);
                i += 1;
            }
            'E' | 'e' if matches!(chars.get(i + 1), Some('+' | '-')) => {
                toks.push(Tok::Exp {
                    plus: chars[i + 1] == '+',
                    upper: c == 'E',
                });
                i += 2;
            }
            _ => {
                let lower = c.to_ascii_lowercase();
                let rest: String = chars[i..].iter().take(7).collect::<String>();
                let rest_lower = rest.to_ascii_lowercase();
                if rest_lower.starts_with("general") {
                    toks.push(Tok::General);
                    i += 7;
                } else if rest_lower.starts_with("am/pm") {
                    toks.push(Tok::Date(DatePart::AmPm {
                        long: true,
                        upper: c == 'A',
                    }));
                    i += 5;
                } else if rest_lower.starts_with("a/p") {
                    toks.push(Tok::Date(DatePart::AmPm {
                        long: false,
                        upper: c == 'A',
                    }));
                    i += 3;
                } else if matches!(lower, 'y' | 'e') {
                    let n = run_len(&chars, i, lower);
                    toks.push(Tok::Date(DatePart::Year(clamp_u8(n))));
                    i += n;
                } else if lower == 'm' {
                    let n = run_len(&chars, i, 'm');
                    toks.push(Tok::Date(DatePart::MonthOrMinute(clamp_u8(n))));
                    i += n;
                } else if lower == 'd' {
                    let n = run_len(&chars, i, 'd');
                    toks.push(Tok::Date(DatePart::Day(clamp_u8(n))));
                    i += n;
                } else if lower == 'h' {
                    let n = run_len(&chars, i, 'h');
                    toks.push(Tok::Date(DatePart::Hour(clamp_u8(n))));
                    i += n;
                } else if lower == 's' {
                    let n = run_len(&chars, i, 's');
                    toks.push(Tok::Date(DatePart::Second(clamp_u8(n))));
                    i += n;
                } else {
                    push_lit(&mut toks, c.encode_utf8(&mut buf));
                    i += 1;
                }
            }
        }
    }
    resolve_minutes(&mut toks);
    let has = |f: &dyn Fn(&Tok) -> bool| toks.iter().any(f);
    let kind = if has(&|t| matches!(t, Tok::Date(_))) {
        Kind::Date
    } else if has(&|t| matches!(t, Tok::General)) {
        Kind::General
    } else if has(&|t| matches!(t, Tok::At)) && !has(&|t| matches!(t, Tok::Digit(_))) {
        Kind::Text
    } else if has(&|t| matches!(t, Tok::Digit(_))) {
        Kind::Number
    } else {
        // Only literals: shown as they are (a number shows no digits).
        Kind::Number
    };
    if kind == Kind::Date {
        // In a date, digits, points and commas are literal text.
        for t in &mut toks {
            let lit = match t {
                Tok::Digit(d) => Some((*d as char).to_string()),
                Tok::Point => Some(".".to_owned()),
                Tok::Comma => Some(",".to_owned()),
                Tok::Slash => Some("/".to_owned()),
                Tok::Percent => Some("%".to_owned()),
                _ => None,
            };
            if let Some(lit) = lit {
                *t = Tok::Lit(lit);
            }
        }
    }
    if kind != Kind::Number {
        // Only a number section knows what a slash means.
        for t in &mut toks {
            if *t == Tok::Slash {
                *t = Tok::Lit("/".to_owned());
            }
        }
    }
    Section {
        condition: condition_found,
        color,
        kind,
        toks,
    }
}

/// `m` is a minute right after an hour or right before a second.
fn resolve_minutes(toks: &mut [Tok]) {
    let dates: Vec<usize> = toks
        .iter()
        .enumerate()
        .filter(|(_, t)| matches!(t, Tok::Date(p) if !matches!(p, DatePart::AmPm { .. })))
        .map(|(i, _)| i)
        .collect();
    for (k, &i) in dates.iter().enumerate() {
        let Tok::Date(DatePart::MonthOrMinute(n)) = toks[i] else {
            continue;
        };
        let before = k
            .checked_sub(1)
            .map(|p| &toks[dates[p]])
            .is_some_and(|t| matches!(t, Tok::Date(DatePart::Hour(_) | DatePart::ElapsedHours(_))));
        let after = dates.get(k + 1).map(|&p| &toks[p]).is_some_and(|t| {
            matches!(
                t,
                Tok::Date(DatePart::Second(_) | DatePart::ElapsedSeconds(_))
            )
        });
        toks[i] = Tok::Date(if (before || after) && n <= 2 {
            DatePart::Minute(n)
        } else {
            DatePart::Month(n)
        });
    }
}

/// Built-in number formats by id, as Excel shows them in en-US (ids
/// 14 and 22 follow the system's short date).
pub fn builtin_code(id: u32) -> Option<&'static str> {
    Some(match id {
        0 => "General",
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        5 => "\"$\"#,##0_);\\(\"$\"#,##0\\)",
        6 => "\"$\"#,##0_);[Red]\\(\"$\"#,##0\\)",
        7 => "\"$\"#,##0.00_);\\(\"$\"#,##0.00\\)",
        8 => "\"$\"#,##0.00_);[Red]\\(\"$\"#,##0.00\\)",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        12 => "# ?/?",
        13 => "# ??/??",
        14 => "m/d/yyyy",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 => "h:mm",
        21 => "h:mm:ss",
        22 => "m/d/yyyy h:mm",
        37 => "#,##0_);\\(#,##0\\)",
        38 => "#,##0_);[Red]\\(#,##0\\)",
        39 => "#,##0.00_);\\(#,##0.00\\)",
        40 => "#,##0.00_);[Red]\\(#,##0.00\\)",
        41 => "_(* #,##0_);_(* \\(#,##0\\);_(* \"-\"_);_(@_)",
        42 => "_(\"$\"* #,##0_);_(\"$\"* \\(#,##0\\);_(\"$\"* \"-\"_);_(@_)",
        43 => "_(* #,##0.00_);_(* \\(#,##0.00\\);_(* \"-\"??_);_(@_)",
        44 => "_(\"$\"* #,##0.00_);_(\"$\"* \\(#,##0.00\\);_(\"$\"* \"-\"??_);_(@_)",
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mm:ss.0",
        48 => "##0.0E+0",
        49 => "@",
        _ => return None,
    })
}

/// The built-in id whose code is `code`, if any.
pub fn builtin_id(code: &str) -> Option<u32> {
    (0..=49).find(|&id| builtin_code(id).is_some_and(|c| c.eq_ignore_ascii_case(code)))
}

impl NumberFormat {
    /// Parses a format code. Never fails: what it can't read shows as text.
    pub fn parse(code: &str) -> NumberFormat {
        let mut sections: Vec<Section> = split_sections(code)
            .iter()
            .take(4)
            .map(|s| parse_section(s))
            .collect();
        if sections.is_empty() {
            sections.push(parse_section("General"));
        }
        NumberFormat { sections }
    }

    /// Why Excel would refuse `code` typed in the Format Cells box, if it
    /// would.
    pub fn check(code: &str) -> Result<(), String> {
        if code.trim().is_empty() {
            return Err("The number format is empty.".to_owned());
        }
        let parts = split_sections(code);
        if parts.len() > 4 {
            return Err("A number format has at most four sections.".to_owned());
        }
        if code.chars().filter(|&c| c == '"').count() % 2 == 1 {
            return Err("A quotation mark isn't closed.".to_owned());
        }
        for part in &parts {
            let section = parse_section(part);
            if section.kind == Kind::Number {
                let points = section.toks.iter().filter(|t| **t == Tok::Point).count();
                let exps = section
                    .toks
                    .iter()
                    .filter(|t| matches!(t, Tok::Exp { .. }))
                    .count();
                if points > 1 || exps > 1 {
                    return Err(format!("Excel can't use the number format \"{code}\"."));
                }
            }
        }
        Ok(())
    }

    /// Whether the format shows dates or times (its first section).
    pub fn is_date(&self) -> bool {
        self.sections.first().is_some_and(|s| s.kind == Kind::Date)
    }

    /// Whether the format is General (its first section).
    pub fn is_general(&self) -> bool {
        self.sections.len() == 1 && self.sections[0].kind == Kind::General
    }

    /// Whether text is formatted (`@` sections): otherwise it shows as it is.
    pub fn formats_text(&self) -> bool {
        self.text_section().is_some()
    }

    fn text_section(&self) -> Option<&Section> {
        match self.sections.len() {
            4 => self.sections.get(3),
            _ => self.sections.iter().find(|s| s.kind == Kind::Text),
        }
    }

    /// `text` as the format shows it, or `None` when it shows as it is.
    pub fn format_text(&self, text: &str) -> Option<Formatted> {
        let section = self.text_section()?;
        let mut out = Formatted {
            color: section.color,
            ..Formatted::default()
        };
        for t in &section.toks {
            match t {
                Tok::Lit(s) => out.text.push_str(s),
                Tok::At => out.text.push_str(text),
                Tok::Fill(c) => out.fill = Some((out.text.len(), *c)),
                Tok::General => out.text.push_str(text),
                _ => {}
            }
        }
        Some(out)
    }

    /// `value` as the format shows it.
    pub fn format_number(&self, value: f64) -> Formatted {
        if !value.is_finite() {
            return Formatted {
                text: "#NUM!".to_owned(),
                ..Formatted::default()
            };
        }
        let (section, value, auto_minus) = self.pick(value);
        let Some(section) = section else {
            return general(value);
        };
        let mut out = match section.kind {
            Kind::General => {
                let mut out = Formatted::default();
                let g = general(value.abs());
                for t in &section.toks {
                    match t {
                        Tok::Lit(s) => out.text.push_str(s),
                        Tok::General => out.text.push_str(&g.text),
                        Tok::Fill(c) => out.fill = Some((out.text.len(), *c)),
                        _ => {}
                    }
                }
                out
            }
            Kind::Number => number(section, value.abs()),
            Kind::Date => date(section, value),
            // A number in a text-only section: General.
            Kind::Text => general(value.abs()),
        };
        out.color = section.color;
        if auto_minus && value < 0.0 && !out.hashes && section.kind != Kind::Date {
            out.text.insert(0, '-');
            if let Some((at, _)) = &mut out.fill {
                *at += 1;
            }
        }
        out
    }

    /// The section for `value`, the value to show and whether a minus is
    /// added.
    fn pick(&self, value: f64) -> (Option<&Section>, f64, bool) {
        let numeric: Vec<&Section> = self
            .sections
            .iter()
            .take(3)
            .filter(|s| s.kind != Kind::Text || self.sections.len() == 1)
            .collect();
        let conditional = numeric.iter().any(|s| s.condition.is_some());
        if conditional {
            for s in &numeric {
                match s.condition {
                    Some((cmp, x)) if cmp.test(value, x) => {
                        // A section only for negatives shows no minus.
                        let negative_only = matches!(cmp, Cmp::Lt | Cmp::Le) && x <= 0.0;
                        return (Some(*s), value, !negative_only);
                    }
                    Some(_) => continue,
                    // The first section without a condition takes the rest.
                    None => return (Some(*s), value, true),
                }
            }
            // No section matches: Excel shows #s.
            return (numeric.last().copied(), value, true);
        }
        match numeric.len() {
            0 => (None, value, true),
            1 => (Some(numeric[0]), value, true),
            2 => {
                if value < 0.0 {
                    (Some(numeric[1]), value, false)
                } else {
                    (Some(numeric[0]), value, true)
                }
            }
            _ => {
                if value > 0.0 {
                    (Some(numeric[0]), value, true)
                } else if value < 0.0 {
                    (Some(numeric[1]), value, false)
                } else {
                    (Some(numeric[2]), value, true)
                }
            }
        }
    }
}

/// Excel's General in a standard-width cell: at most 11 characters,
/// scientific below 1e-9 and from 1e11 on.
pub fn general(value: f64) -> Formatted {
    let text = general_text(value);
    Formatted {
        text,
        ..Formatted::default()
    }
}

fn general_text(value: f64) -> String {
    if value == 0.0 {
        return "0".to_owned();
    }
    let abs = value.abs();
    let sign = if value < 0.0 { "-" } else { "" };
    if (1e-9..1e11).contains(&abs) {
        let (digits, point) = decimal(abs);
        let int_digits = usize::try_from(point.max(1)).unwrap_or(1);
        let decimals = 10usize.saturating_sub(int_digits).min(9);
        let (int, frac) = round_to(&digits, point, decimals);
        let frac = frac.trim_end_matches('0');
        let int = if int.is_empty() { "0" } else { int.as_str() };
        if frac.is_empty() {
            // Rounded away entirely (0.0000000001): scientific instead.
            if int == "0" {
                return scientific_general(value);
            }
            format!("{sign}{int}")
        } else {
            format!("{sign}{int}.{frac}")
        }
    } else {
        scientific_general(value)
    }
}

/// `value` in General in at most `chars` characters, as Excel shows a
/// General number in a column too narrow for it: fewer decimals, else
/// scientific with fewer digits. `None` when nothing fits (`####`).
pub fn general_fit(value: f64, chars: usize) -> Option<String> {
    let full = general_text(value);
    if full.chars().count() <= chars {
        return Some(full);
    }
    let abs = value.abs();
    let sign = if value < 0.0 { "-" } else { "" };
    if (1e-9..1e11).contains(&abs) {
        let (digits, point) = decimal(abs);
        let int_digits = usize::try_from(point.max(1)).unwrap_or(1);
        // Room for the sign, the integer digits and the point.
        let used = sign.len() + int_digits + 1;
        if chars > used {
            let (int, frac) = round_to(&digits, point, chars - used);
            let frac = frac.trim_end_matches('0');
            let int = if int.is_empty() { "0" } else { int.as_str() };
            let text = if frac.is_empty() {
                format!("{sign}{int}")
            } else {
                format!("{sign}{int}.{frac}")
            };
            if text.chars().count() <= chars && text.trim_start_matches('-') != "0" {
                return Some(text);
            }
        }
        if abs >= 1.0 {
            let (int, _) = round_to(&digits, point, 0);
            let text = format!("{sign}{int}");
            if text.len() <= chars {
                return Some(text);
            }
        }
    }
    (0..=5)
        .rev()
        .map(|d| scientific_with(value, d))
        .find(|t| t.chars().count() <= chars)
}

fn scientific_general(value: f64) -> String {
    scientific_with(value, 5)
}

fn scientific_with(value: f64, decimals: usize) -> String {
    let s = format!("{:.*e}", decimals, value.abs());
    let (mantissa, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let mantissa = if mantissa.contains('.') {
        mantissa.trim_end_matches('0').trim_end_matches('.')
    } else {
        mantissa
    };
    let sign = if value < 0.0 { "-" } else { "" };
    let esign = if exp < 0 { '-' } else { '+' };
    format!("{sign}{mantissa}E{esign}{:02}", exp.abs())
}

/// The 15 significant digits of `abs` (> 0, finite) without trailing
/// zeros, and where the point goes: `abs = 0.DIGITS × 10^point`.
fn decimal(abs: f64) -> (Vec<u8>, i32) {
    let s = format!("{abs:.14e}");
    let (mantissa, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let mut digits: Vec<u8> = mantissa.bytes().filter(u8::is_ascii_digit).collect();
    while digits.len() > 1 && digits.last() == Some(&b'0') {
        digits.pop();
    }
    if digits == *b"0" {
        return (Vec::new(), 0);
    }
    (digits, exp + 1)
}

/// Rounds `0.DIGITS × 10^point` half away from zero to `decimals`
/// decimals: (integer digits without leading zeros, `decimals` digits).
fn round_to(digits: &[u8], point: i32, decimals: usize) -> (String, String) {
    let keep = i64::from(point) + i64::try_from(decimals).unwrap_or(i64::MAX / 4);
    let mut kept: Vec<u8> = if keep <= 0 {
        Vec::new()
    } else {
        let keep = usize::try_from(keep).unwrap_or(usize::MAX);
        let mut v: Vec<u8> = digits.iter().take(keep).copied().collect();
        v.resize(keep, b'0');
        v
    };
    let mut point = point;
    let next = usize::try_from(keep)
        .ok()
        .and_then(|k| digits.get(k))
        .copied();
    let round_up = match next {
        Some(d) => d >= b'5',
        // keep < 0: everything is below the last kept place.
        None if keep < 0 => false,
        None => false,
    };
    // keep == 0 and the first digit is ≥ 5: rounds up to one unit.
    let round_up = round_up || (keep == 0 && digits.first().is_some_and(|&d| d >= b'5'));
    if round_up {
        let mut i = kept.len();
        loop {
            if i == 0 {
                kept.insert(0, b'1');
                point += 1;
                break;
            }
            i -= 1;
            if kept[i] == b'9' {
                kept[i] = b'0';
            } else {
                kept[i] += 1;
                break;
            }
        }
        if keep <= 0 && kept == *b"1" {
            // The unit is 10^-decimals.
            let mut frac = "0".repeat(decimals.saturating_sub(1));
            frac.push('1');
            if decimals == 0 {
                return ("1".to_owned(), String::new());
            }
            return (String::new(), frac);
        }
    }
    let int_len = usize::try_from(point.max(0)).unwrap_or(0).min(kept.len());
    let int: String = kept[..int_len].iter().map(|&b| b as char).collect();
    let mut frac: String = kept[int_len..].iter().map(|&b| b as char).collect();
    if point < 0 {
        let zeros = usize::try_from(-point).unwrap_or(0);
        frac = "0".repeat(zeros) + &frac;
    }
    frac.truncate(decimals);
    while frac.len() < decimals {
        frac.push('0');
    }
    let int = int.trim_start_matches('0').to_owned();
    (int, frac)
}

/// A number section's layout.
struct Layout {
    /// Digit placeholders before the point (or the fraction / exponent).
    int: Vec<u8>,
    frac: Vec<u8>,
    exp: Vec<u8>,
    grouping: bool,
    scale: i32,
    percent: i32,
}

fn layout(section: &Section) -> Layout {
    let toks = &section.toks;
    let mut l = Layout {
        int: Vec::new(),
        frac: Vec::new(),
        exp: Vec::new(),
        grouping: false,
        scale: 0,
        percent: 0,
    };
    let mut part = 0; // 0 int, 1 frac, 2 exp
    for (i, t) in toks.iter().enumerate() {
        match t {
            Tok::Digit(d) => match part {
                0 => l.int.push(*d),
                1 => l.frac.push(*d),
                _ => l.exp.push(*d),
            },
            Tok::Point if part == 0 => part = 1,
            Tok::Exp { .. } => part = 2,
            Tok::Percent => l.percent += 1,
            Tok::Comma if toks[..i].iter().any(|t| matches!(t, Tok::Digit(_))) => {
                // Between integer digits it groups thousands; after the
                // last digits it divides by 1,000.
                let next = toks[i + 1..].iter().find(|t| !matches!(t, Tok::Comma));
                if matches!(next, Some(Tok::Digit(_))) {
                    l.grouping |= part == 0;
                } else {
                    l.scale += 1;
                }
            }
            _ => {}
        }
    }
    l
}

fn number(section: &Section, abs: f64) -> Formatted {
    if section.toks.contains(&Tok::Slash)
        && let Some(out) = fraction(section, abs)
    {
        return out;
    }
    let l = layout(section);
    let mut x = abs * 100f64.powi(l.percent) / 1000f64.powi(l.scale);
    if !x.is_finite() {
        x = 0.0;
    }
    let has_exp = section.toks.iter().any(|t| matches!(t, Tok::Exp { .. }));
    let mut exponent = 0i32;
    if has_exp && x != 0.0 {
        let step = i32::try_from(l.int.len().max(1)).unwrap_or(1);
        let mut e = x.log10().floor() as i32;
        if step > 1 {
            e = e.div_euclid(step) * step;
        }
        let mut m = x / 10f64.powi(e);
        // Rounding the mantissa may carry it to the next power.
        let (digits, point) = decimal(m);
        let (int, _) = round_to(&digits, point, l.frac.len());
        if int.len() > usize::try_from(step).unwrap_or(1) {
            e += step;
            m = x / 10f64.powi(e);
        }
        exponent = e;
        x = m;
    }
    let (int_digits, frac_digits) = if x == 0.0 {
        (String::new(), "0".repeat(l.frac.len()))
    } else {
        let (digits, point) = decimal(x);
        round_to(&digits, point, l.frac.len())
    };
    // Integer placeholders, filled from the right.
    let n_int = l.int.len();
    let mut int_out: Vec<String> = vec![String::new(); n_int];
    let digits: Vec<char> = int_digits.chars().collect();
    let mut d = digits.len();
    for p in (0..n_int).rev() {
        if d > 0 {
            d -= 1;
            int_out[p].push(digits[d]);
        } else {
            match l.int[p] {
                b'0' => int_out[p].push('0'),
                b'?' => int_out[p].push(' '),
                _ => {}
            }
        }
    }
    if n_int > 0 && d > 0 {
        let rest: String = digits[..d].iter().collect();
        int_out[0].insert_str(0, &rest);
    }
    let int_text = if l.grouping {
        let all: String = int_out.concat();
        group(&all)
    } else {
        String::new()
    };
    // Decimal placeholders: trailing zeros go for `#`, become spaces for `?`.
    let mut frac_out: Vec<Option<char>> = frac_digits.chars().map(Some).collect();
    for p in (0..frac_out.len()).rev() {
        if frac_out[p] != Some('0') {
            break;
        }
        match l.frac.get(p) {
            Some(b'#') => frac_out[p] = None,
            Some(b'?') => frac_out[p] = Some(' '),
            _ => break,
        }
    }
    let mut out = Formatted::default();
    let mut part = 0;
    let (mut ii, mut fi, mut ei) = (0usize, 0usize, 0usize);
    let exp_text = exponent.abs().to_string();
    let exp_chars: Vec<char> = exp_text.chars().collect();
    let mut buf = String::new();
    for (i, t) in section.toks.iter().enumerate() {
        match t {
            Tok::Lit(s) => out.text.push_str(s),
            Tok::Fill(c) => out.fill = Some((out.text.len(), *c)),
            Tok::Digit(_) => match part {
                0 => {
                    if l.grouping {
                        if ii == 0 {
                            out.text.push_str(&int_text);
                        }
                    } else if let Some(s) = int_out.get(ii) {
                        out.text.push_str(s);
                    }
                    ii += 1;
                }
                1 => {
                    if let Some(Some(c)) = frac_out.get(fi) {
                        out.text.push(*c);
                    }
                    fi += 1;
                }
                _ => {
                    // Exponent digits: as many as needed, at least the
                    // placeholders.
                    let n = l.exp.len();
                    if ei == 0 {
                        buf.clear();
                        let pad = n.saturating_sub(exp_chars.len());
                        for k in 0..pad {
                            buf.push(match l.exp.get(k) {
                                Some(b'0') => '0',
                                Some(b'?') => ' ',
                                _ => continue,
                            });
                        }
                        buf.extend(exp_chars.iter());
                        out.text.push_str(&buf);
                    }
                    ei += 1;
                }
            },
            Tok::Point => {
                if part == 0 {
                    part = 1;
                    // Excel keeps the point even with no decimals shown.
                    out.text.push('.');
                } else {
                    out.text.push('.');
                }
            }
            Tok::Exp { plus, upper } => {
                part = 2;
                out.text.push(if *upper { 'E' } else { 'e' });
                if exponent < 0 {
                    out.text.push('-');
                } else if *plus {
                    out.text.push('+');
                }
            }
            Tok::Percent => out.text.push('%'),
            Tok::Comma => {
                // Before any digit it is neither grouping nor scaling: text.
                if !section.toks[..i].iter().any(|t| matches!(t, Tok::Digit(_))) {
                    out.text.push(',');
                }
            }
            Tok::Slash => out.text.push('/'),
            Tok::At => {}
            Tok::General => out.text.push_str(&general_text(abs)),
            Tok::Date(_) => {}
        }
    }
    out
}

fn group(digits: &str) -> String {
    let chars: Vec<char> = digits.chars().collect();
    // Only digits are grouped; padding spaces from `?` stay in front.
    let first_digit = chars
        .iter()
        .position(|c| c.is_ascii_digit())
        .unwrap_or(chars.len());
    let (lead, body) = chars.split_at(first_digit);
    let mut out: String = lead.iter().collect();
    let n = body.len();
    for (i, c) in body.iter().enumerate() {
        out.push(*c);
        let left = n - i - 1;
        if left > 0 && left % 3 == 0 {
            out.push(',');
        }
    }
    out
}

/// `# ?/?`, `?/8`, `0 ??/100`.
fn fraction(section: &Section, abs: f64) -> Option<Formatted> {
    let toks = &section.toks;
    let slash = toks.iter().position(|t| *t == Tok::Slash)?;
    // Numerator: the digit run right before the slash; denominator: the
    // digits after it (placeholders or a fixed number).
    let mut num_start = slash;
    while num_start > 0 && matches!(toks[num_start - 1], Tok::Digit(_)) {
        num_start -= 1;
    }
    if num_start == slash {
        return None;
    }
    let mut den_end = slash + 1;
    while den_end < toks.len() && matches!(toks[den_end], Tok::Digit(_)) {
        den_end += 1;
    }
    let den_toks = &toks[slash + 1..den_end];
    // A fixed denominator is written as digits in a literal (`?/16`).
    let (fixed, den_len, den_end) = if den_toks.is_empty() {
        match toks.get(slash + 1) {
            Some(Tok::Lit(s)) => {
                let n: String = s.chars().take_while(char::is_ascii_digit).collect();
                let value: u64 = n.parse().ok()?;
                (Some(value.max(1)), n.len(), slash + 2)
            }
            _ => return None,
        }
    } else {
        (None, den_toks.len(), den_end)
    };
    let int_places: Vec<u8> = toks[..num_start]
        .iter()
        .filter_map(|t| match t {
            Tok::Digit(d) => Some(*d),
            _ => None,
        })
        .collect();
    let has_int = !int_places.is_empty();
    let (whole, rest) = if has_int {
        (abs.trunc(), abs.fract())
    } else {
        (0.0, abs)
    };
    let (mut n, d) = match fixed {
        Some(d) => (((rest * d as f64) + 0.5).floor() as u64, d),
        None => best_fraction(
            rest,
            10u64.pow(u32::try_from(den_len.min(6)).unwrap_or(1)) - 1,
        ),
    };
    let mut whole = whole as u64;
    if has_int && n == d && d > 0 {
        whole += 1;
        n = 0;
    }
    let num_places: Vec<u8> = toks[num_start..slash]
        .iter()
        .filter_map(|t| match t {
            Tok::Digit(d) => Some(*d),
            _ => None,
        })
        .collect();
    let mut out = Formatted::default();
    let pad = |s: String, places: &[u8], left: bool| -> String {
        let width = places.len();
        if s.len() >= width {
            return s;
        }
        let fill = " ".repeat(width - s.len());
        if left { fill + &s } else { s + &fill }
    };
    let blank_fraction = has_int && n == 0;
    for (i, t) in toks.iter().enumerate() {
        if i == num_start {
            if blank_fraction {
                let width = num_places.len() + 1 + den_len;
                out.text.push_str(&" ".repeat(width));
            } else {
                out.text.push_str(&pad(n.to_string(), &num_places, true));
                out.text.push('/');
                let den = d.to_string();
                if fixed.is_some() {
                    out.text.push_str(&den);
                } else {
                    out.text.push_str(&pad(den, &vec![b'?'; den_len], false));
                }
            }
            continue;
        }
        if i > num_start && i < den_end {
            continue;
        }
        match t {
            Tok::Lit(s) => {
                // The separator between whole and fraction disappears with a
                // blank whole part.
                if has_int && i < num_start && whole == 0 && !blank_fraction {
                    out.text.push_str(&" ".repeat(s.chars().count()));
                } else {
                    out.text.push_str(s);
                }
            }
            Tok::Fill(c) => out.fill = Some((out.text.len(), *c)),
            Tok::Digit(_) if i < num_start => {
                // The whole part, at the first integer placeholder.
                let first = toks[..num_start]
                    .iter()
                    .position(|t| matches!(t, Tok::Digit(_)));
                if first == Some(i) {
                    let text = if whole == 0 {
                        if blank_fraction || int_places.contains(&b'0') {
                            "0".to_owned()
                        } else {
                            " ".repeat(int_places.len())
                        }
                    } else {
                        whole.to_string()
                    };
                    out.text.push_str(&text);
                }
            }
            Tok::Percent => out.text.push('%'),
            _ => {}
        }
    }
    Some(out)
}

/// The fraction n/d nearest `x` (0 ≤ x < 1 usually) with d ≤ `max_den`.
fn best_fraction(x: f64, max_den: u64) -> (u64, u64) {
    let max_den = max_den.max(1);
    let mut best = ((x).round() as u64, 1u64);
    let mut best_err = (x - best.0 as f64).abs();
    for d in 1..=max_den {
        let n = (x * d as f64).round();
        let err = (x - n / d as f64).abs();
        if err < best_err - 1e-12 {
            best = (n as u64, d);
            best_err = err;
            if err == 0.0 {
                break;
            }
        }
    }
    best
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// Excel's 1900 date system: serial 1 is 1900-01-01, serial 60 the
/// 29 February 1900 Excel counts, serial 0 "1900-01-00".
pub fn serial_to_date(serial: i64) -> (i64, u32, u32) {
    if serial == 0 {
        return (1900, 1, 0);
    }
    if serial == 60 {
        return (1900, 2, 29);
    }
    // Days since 1899-12-31 (serial 1 = 1900-01-01), skipping the fake day.
    let days = if serial < 60 { serial } else { serial - 1 };
    // 1899-12-31 is day 693_595 from 0000-03-01 style epoch: use civil
    // conversion from 1970-01-01 (serial 25569).
    let unix_days = days - 25568;
    civil_from_days(unix_days)
}

/// Howard Hinnant's algorithm: days since 1970-01-01 → (y, m, d).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (
        y,
        u32::try_from(m).unwrap_or(1),
        u32::try_from(d).unwrap_or(1),
    )
}

fn date(section: &Section, value: f64) -> Formatted {
    let hashes = Formatted {
        hashes: true,
        ..Formatted::default()
    };
    let elapsed = section.toks.iter().any(|t| {
        matches!(
            t,
            Tok::Date(
                DatePart::ElapsedHours(_)
                    | DatePart::ElapsedMinutes(_)
                    | DatePart::ElapsedSeconds(_)
            )
        )
    });
    if value < 0.0 && !elapsed {
        return hashes;
    }
    if value >= 2_958_466.0 {
        return hashes;
    }
    let sub_digits = section
        .toks
        .iter()
        .find_map(|t| match t {
            Tok::Date(DatePart::SubSecond(n)) => Some(u32::from(*n)),
            _ => None,
        })
        .unwrap_or(0);
    let per_second = 10i64.pow(sub_digits);
    let units_per_day = 86_400 * per_second;
    let negative = value < 0.0;
    let total_units = (value.abs() * units_per_day as f64).round() as i64;
    let day = total_units.div_euclid(units_per_day);
    let in_day = total_units.rem_euclid(units_per_day);
    let sub = in_day % per_second;
    let secs = in_day / per_second;
    let (h, mi, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    let (y, mo, d) = serial_to_date(day);
    let weekday = usize::try_from((day + 6).rem_euclid(7)).unwrap_or(0);
    let twelve = section
        .toks
        .iter()
        .any(|t| matches!(t, Tok::Date(DatePart::AmPm { .. })));
    let mut out = Formatted::default();
    if negative {
        out.text.push('-');
    }
    let num = |out: &mut String, n: i64, width: u8| {
        let _ = write!(out, "{n:0width$}", width = usize::from(width));
    };
    for t in &section.toks {
        match t {
            Tok::Lit(s) => out.text.push_str(s),
            Tok::Fill(c) => out.fill = Some((out.text.len(), *c)),
            Tok::At | Tok::General => {}
            Tok::Date(p) => match *p {
                DatePart::Year(n) => {
                    if n <= 2 {
                        num(&mut out.text, y.rem_euclid(100), 2);
                    } else {
                        num(&mut out.text, y, 4);
                    }
                }
                DatePart::Month(n) | DatePart::MonthOrMinute(n) => {
                    let name = MONTHS[usize::try_from(mo.clamp(1, 12) - 1).unwrap_or(0)];
                    match n {
                        1 => num(&mut out.text, i64::from(mo), 1),
                        2 => num(&mut out.text, i64::from(mo), 2),
                        3 => out.text.push_str(&name[..3]),
                        5 => out.text.push_str(&name[..1]),
                        _ => out.text.push_str(name),
                    }
                }
                DatePart::Day(n) => match n {
                    1 => num(&mut out.text, i64::from(d), 1),
                    2 => num(&mut out.text, i64::from(d), 2),
                    3 => out.text.push_str(&DAYS[weekday][..3]),
                    _ => out.text.push_str(DAYS[weekday]),
                },
                DatePart::Hour(n) => {
                    let hour = if twelve {
                        match h % 12 {
                            0 => 12,
                            x => x,
                        }
                    } else {
                        h
                    };
                    num(&mut out.text, hour, n.min(2));
                }
                DatePart::Minute(n) => num(&mut out.text, mi, n.min(2)),
                DatePart::Second(n) => num(&mut out.text, s, n.min(2)),
                DatePart::SubSecond(n) => {
                    out.text.push('.');
                    num(&mut out.text, sub, n);
                }
                DatePart::AmPm { long, upper } => {
                    let pm = h >= 12;
                    let text = match (long, pm) {
                        (true, false) => "AM",
                        (true, true) => "PM",
                        (false, false) => "A",
                        (false, true) => "P",
                    };
                    if upper {
                        out.text.push_str(text);
                    } else {
                        out.text.push_str(&text.to_ascii_lowercase());
                    }
                }
                DatePart::ElapsedHours(n) => num(&mut out.text, day * 24 + h, n),
                DatePart::ElapsedMinutes(n) => num(&mut out.text, (day * 24 + h) * 60 + mi, n),
                DatePart::ElapsedSeconds(n) => {
                    num(&mut out.text, ((day * 24 + h) * 60 + mi) * 60 + s, n);
                }
            },
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(code: &str, v: f64) -> String {
        NumberFormat::parse(code).format_number(v).text
    }

    #[test]
    fn general_fits_narrow_columns() {
        assert_eq!(general_fit(1234.5678, 7).as_deref(), Some("1234.57"));
        assert_eq!(general_fit(1234.5678, 4).as_deref(), Some("1235"));
        assert_eq!(general_fit(123_456_789.0, 7).as_deref(), Some("1.2E+08"));
        assert_eq!(general_fit(-0.123456, 5).as_deref(), Some("-0.12"));
        assert_eq!(general_fit(1234.5678, 3), None);
    }

    #[test]
    fn general_matches_excel() {
        assert_eq!(f("General", 1234.5678), "1234.5678");
        assert_eq!(f("General", 1.0 / 3.0), "0.333333333");
        assert_eq!(f("General", -1.0 / 3.0), "-0.333333333");
        assert_eq!(f("General", 1234.56789012), "1234.56789");
        assert_eq!(f("General", 0.0), "0");
        assert_eq!(f("General", 45000.75), "45000.75");
        assert_eq!(f("General", 123456789012.0), "1.23457E+11");
        assert_eq!(f("General", 0.1 + 0.2), "0.3");
        assert_eq!(f("General", 1e-10), "1E-10");
        assert_eq!(f("General", 12345678901.0), "12345678901");
    }

    #[test]
    fn numbers() {
        assert_eq!(f("0.00", 1234.5678), "1234.57");
        assert_eq!(f("0.0", 0.25), "0.3");
        assert_eq!(f("0.00", 1.005), "1.01");
        assert_eq!(f("#,##0.00", 1234.5678), "1,234.57");
        assert_eq!(f("#,##0.00", -1234567.891), "-1,234,567.89");
        assert_eq!(f("#,##0", 0.4), "0");
        assert_eq!(f("#,##0_);[Red](#,##0)", -1234.5678), "(1,235)");
        assert_eq!(f("#,##0_);[Red](#,##0)", 1234.5678), "1,235 ");
        assert_eq!(f("0%", 0.25), "25%");
        assert_eq!(f("0.00%", 0.12345), "12.35%");
        assert_eq!(f("$#,##0.00", -1234.5678), "-$1,234.57");
        assert_eq!(f("#.##", 1.5), "1.5");
        assert_eq!(f("#.##", 1.0), "1.");
        assert_eq!(f("0.0?", 1.5), "1.5 ");
        assert_eq!(f("000-00-0000", 123456789.0), "123-45-6789");
        assert_eq!(f("#,##0,\"K\"", 45000.0), "45K");
        assert_eq!(f("0.0,,\"M\"", 2_500_000.0), "2.5M");
        assert_eq!(f("0.00;-0.00;\"zero\"", 0.0), "zero");
        assert_eq!(f("[Blue]0.0", 0.25), "0.3");
        assert_eq!(f("\"Total: \"0", 7.0), "Total: 7");
        assert_eq!(f("[$€-x-euro2] #,##0.00", 1234.5678), "€ 1,234.57");
        assert_eq!(f("#", 0.0), "");
        assert_eq!(f("0", 1e20), "100000000000000000000");
    }

    #[test]
    fn accounting_fills_the_cell() {
        let code = "_(\"$\"* #,##0.00_);_(\"$\"* \\(#,##0.00\\);_(\"$\"* \"-\"??_);_(@_)";
        let fmt = NumberFormat::parse(code);
        let pos = fmt.format_number(1234.5678);
        assert_eq!(pos.text, " $1,234.57 ");
        assert_eq!(pos.fill, Some((2, ' ')));
        assert_eq!(fmt.format_number(-1234.5678).text, " $(1,234.57)");
        assert_eq!(fmt.format_number(0.0).text, " $-   ");
        let text = fmt.format_text("abc").unwrap_or_default();
        assert_eq!(text.text, " abc ");
    }

    #[test]
    fn scientific() {
        assert_eq!(f("0.00E+00", 1234.5678), "1.23E+03");
        assert_eq!(f("0.00E+00", 0.25), "2.50E-01");
        assert_eq!(f("0.00E+00", -1234.5678), "-1.23E+03");
        assert_eq!(f("##0.0E+0", 1234.5678), "1.2E+3");
        assert_eq!(f("##0.0E+0", 45000.75), "45.0E+3");
        assert_eq!(f("0.00E+00", 9.999), "1.00E+01");
        assert_eq!(f("0E+0", 0.0), "0E+0");
    }

    #[test]
    fn fractions() {
        assert_eq!(f("# ?/?", 1234.5678), "1234 4/7");
        assert_eq!(f("# ??/??", 1234.5678), "1234 46/81");
        assert_eq!(f("# ?/?", 0.25), "  1/4");
        assert_eq!(f("# ?/?", 3.0), "3    ");
        assert_eq!(f("?/?", 1.5), "3/2");
        assert_eq!(f("# ?/8", 2.3), "2 2/8");
        assert_eq!(f("# ?/?", 0.0), "0    ");
    }

    #[test]
    fn dates_and_times() {
        assert_eq!(f("m/d/yyyy", 45000.75), "3/15/2023");
        assert_eq!(f("m/d/yyyy", 0.0), "1/0/1900");
        assert_eq!(f("m/d/yyyy", 60.0), "2/29/1900");
        assert_eq!(f("m/d/yyyy", 61.0), "3/1/1900");
        assert_eq!(f("m/d/yyyy", 1.0), "1/1/1900");
        assert_eq!(f("d-mmm-yy", 45000.75), "15-Mar-23");
        assert_eq!(
            f("dddd, mmmm d, yyyy", 45000.0),
            "Wednesday, March 15, 2023"
        );
        assert_eq!(f("mmmmm", 45000.0), "M");
        assert_eq!(f("h:mm AM/PM", 0.25), "6:00 AM");
        assert_eq!(f("h:mm AM/PM", 45000.75), "6:00 PM");
        assert_eq!(f("h:mm AM/PM", 0.0), "12:00 AM");
        assert_eq!(f("h:mm:ss", 1234.5678), "13:37:38");
        assert_eq!(f("[h]:mm:ss", 1.5), "36:00:00");
        assert_eq!(f("mm:ss.0", 0.000_011_574), "00:01.0");
        assert_eq!(f("hh:mm", 0.999_999_9), "00:00");
        assert_eq!(f("yyyy-mm-dd hh:mm", 45000.5), "2023-03-15 12:00");
        assert_eq!(f("[h]:mm", -0.5), "-12:00");
        assert!(NumberFormat::parse("m/d/yyyy").format_number(-1.0).hashes);
        assert!(NumberFormat::parse("m/d/yyyy").is_date());
    }

    #[test]
    fn text_and_sections() {
        let at = NumberFormat::parse("@");
        assert_eq!(at.format_number(1234.5678).text, "1234.5678");
        assert_eq!(at.format_text("x").map(|f| f.text), Some("x".to_owned()));
        assert_eq!(NumberFormat::parse("0.00").format_text("x"), None);
        let four = NumberFormat::parse("0;-0;0;\"<\"@\">\"");
        assert_eq!(
            four.format_text("hi").map(|f| f.text),
            Some("<hi>".to_owned())
        );
        let cond = NumberFormat::parse("[>=1000]#,##0,\"K\";0");
        assert_eq!(cond.format_number(45000.0).text, "45K");
        assert_eq!(cond.format_number(-1234.5678).text, "-1235");
        let red = NumberFormat::parse("0;[Red]0");
        assert_eq!(
            red.format_number(-5.0).color,
            Some(FormatColor::Rgb(0xFF0000))
        );
        assert_eq!(red.format_number(-5.0).text, "5");
        let c = NumberFormat::parse("[Color10]0");
        assert_eq!(c.format_number(1.0).color, Some(FormatColor::Indexed(17)));
    }

    #[test]
    fn checks_codes() {
        assert!(NumberFormat::check("0.00").is_ok());
        assert!(NumberFormat::check("0;0;0;@;0").is_err());
        assert!(NumberFormat::check("0.0.0").is_err());
        assert!(NumberFormat::check("\"abc").is_err());
        assert_eq!(builtin_id("0.00%"), Some(10));
        assert_eq!(builtin_code(14), Some("m/d/yyyy"));
    }
}
