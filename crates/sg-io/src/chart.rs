//! Chart parts (`xl/charts/chartN.xml`): read into [`sg_calc::chart`],
//! written back, and edited.
//!
//! The XML is held element by element as it was written, so whatever we
//! don't know of a chart is still there when it is saved; an edit changes
//! only the elements it is about. The values the file repeats from the
//! cells are left out while the chart is open and written anew from the
//! cells ([`write`]).

use std::fmt::Write as _;
use std::sync::Arc;

use quick_xml::Reader;
use quick_xml::events::Event;
use sg_calc::chart::{
    Axis, AxisKind, AxisLabels, Blanks, Chart, ChartTheme, Crossing, Dash, Element, Group,
    Grouping, Ink, Kind, LabelPlace, Labels, Layout, Legend, Link, Look, Marker, Node, Paint,
    PointLook, Points, Series, Side, Source, Spec, Stroke, Symbol, TextStyle, Ticks, Title, Unit,
    Use,
};
use sg_calc::style::numfmt::NumberFormat;

use crate::xml::{escape, local};

pub(crate) const CHART_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";
pub(crate) const CHART_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart";
pub(crate) const CHART_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";

// ----- Reading the XML -----------------------------------------------------

/// The chart of a part's `text`; `part`: its path.
pub fn read(text: &str, part: Option<Arc<str>>, theme: &ChartTheme) -> Result<Chart, String> {
    let (xml, links) = tree(text)?;
    if xml.1.name != "chartSpace" {
        return Err(format!("a <{}> isn't a chart", xml.1.name));
    }
    let spec = describe(&xml.1, &links, theme);
    Ok(Chart::new(xml, links, spec, part))
}

type Xml = (String, Element, String);

/// Cuts `text` into elements, its references and their values taken out.
fn tree(text: &str) -> Result<(Xml, Vec<Link>), String> {
    let bad = |e: &dyn std::fmt::Display| format!("bad chart: {e}");
    // Bytes of points taken without the reader, which doesn't count them.
    let mut skimmed = 0usize;
    let position = |r: &Reader<&[u8]>, skimmed: usize| {
        usize::try_from(r.buffer_position()).map_or(usize::MAX, |p| p + skimmed)
    };
    let mut reader = Reader::from_str(text);
    let mut stack: Vec<Element> = Vec::new();
    let mut links: Vec<Link> = Vec::new();
    // The values of the references being read.
    let mut saved: Vec<Option<Points>> = Vec::new();
    let mut head = 0;
    loop {
        let from = position(&reader, skimmed);
        let event = reader.read_event().map_err(|e| bad(&e))?;
        let to = position(&reader, skimmed);
        let raw = text.get(from..to).ok_or("bad chart: positions")?;
        match event {
            Event::Start(tag) => {
                let name = local(tag.name().0).to_owned();
                if stack.is_empty() {
                    head = from;
                }
                if matches!(name.as_str(), "strCache" | "numCache" | "multiLvlStrCache")
                    && let Some(slot) = saved.last_mut()
                {
                    *slot = Some(read_cache(&mut reader, &mut skimmed)?);
                    continue;
                }
                if is_reference(&name) {
                    saved.push(None);
                }
                stack.push(Element {
                    open: raw.to_owned(),
                    name,
                    ..Element::default()
                });
            }
            Event::Empty(tag) => {
                let element = Element {
                    open: raw.to_owned(),
                    name: local(tag.name().0).to_owned(),
                    ..Element::default()
                };
                match stack.last_mut() {
                    Some(parent) => parent.children.push(Node::Element(element)),
                    None => {
                        let before = text[..from].to_owned();
                        return Ok(((before, element, text[to..].to_owned()), links));
                    }
                }
            }
            Event::End(_) => {
                let mut element = stack.pop().ok_or("bad chart: an end too many")?;
                element.close = raw.to_owned();
                let node = match element.name.as_str() {
                    name if is_reference(name) => {
                        let saved = saved.pop().flatten();
                        take_reference(element, saved, &stack, &mut links)
                    }
                    "f" | "sqref" if !stack.last().is_some_and(|p| is_reference(&p.name)) => {
                        let formula = element.text();
                        element.children = vec![Node::Link(links.len())];
                        links.push(Link {
                            formula: formula.into(),
                            used: Use::Text,
                            open: None,
                            saved: None,
                        });
                        Node::Element(element)
                    }
                    _ => Node::Element(element),
                };
                match (stack.last_mut(), node) {
                    (Some(parent), node) => parent.children.push(node),
                    (None, Node::Element(root)) => {
                        let before = text[..head].to_owned();
                        return Ok(((before, root, text[to..].to_owned()), links));
                    }
                    (None, _) => return Err("bad chart: no root".to_owned()),
                }
            }
            Event::Eof => return Err("bad chart: it ends early".to_owned()),
            _ => {
                if let Some(parent) = stack.last_mut() {
                    match parent.children.last_mut() {
                        Some(Node::Text(t)) => t.push_str(raw),
                        _ => parent.children.push(Node::Text(raw.to_owned())),
                    }
                }
            }
        }
    }
}

fn is_reference(name: &str) -> bool {
    matches!(name, "strRef" | "numRef" | "multiLvlStrRef")
}

/// The link a `<c:strRef>` (or its like) makes, in its place.
fn take_reference(
    mut element: Element,
    saved: Option<Points>,
    stack: &[Element],
    links: &mut Vec<Link>,
) -> Node {
    let formula = element.child("f").map(Element::text).unwrap_or_default();
    let used = match stack.last().map(|p| p.name.as_str()) {
        Some("tx") => Use::Name,
        Some("cat" | "xVal") => Use::Categories,
        _ => Use::Values,
    };
    let more = element
        .children
        .iter()
        .any(|n| matches!(n, Node::Element(e) if e.name != "f"));
    let at = links.len();
    links.push(Link {
        formula: formula.into(),
        used,
        open: more.then(|| element.name.as_str().into()),
        saved: saved.map(Arc::new),
    });
    if !more {
        return Node::Link(at);
    }
    element
        .children
        .retain(|n| !matches!(n, Node::Element(e) if e.name == "f"));
    element.children.insert(0, Node::Link(at));
    Node::Element(element)
}

/// Points from the start of `rest` on, written as Excel does
/// (`<c:pt idx="0"><c:v>12</c:v></c:pt>`): far quicker than event by event,
/// and large charts hold hundreds of thousands. Gives each to `put` and
/// returns the bytes taken; stops before anything else, which is read as
/// any XML.
fn skim_points(rest: &[u8], prefix: &str, mut put: impl FnMut(usize, &str)) -> usize {
    let open = format!("<{prefix}pt idx=\"");
    let middle = format!("\"><{prefix}v>");
    let close = format!("</{prefix}v></{prefix}pt>");
    let mut left = rest;
    let mut one = || {
        let r = left.strip_prefix(open.as_bytes())?;
        let digits = r.iter().take(7).take_while(|b| b.is_ascii_digit()).count();
        let at = r[..digits]
            .iter()
            .fold(0, |n, b| n * 10 + usize::from(b - b'0'));
        let r = r[digits..].strip_prefix(middle.as_bytes())?;
        let end = r.iter().position(|b| matches!(b, b'<' | b'&' | b'\r'))?;
        let text = std::str::from_utf8(&r[..end]).ok()?;
        let r = r[end..].strip_prefix(close.as_bytes())?;
        if digits == 0 || at >= sg_calc::MAX_ROWS as usize {
            return None;
        }
        put(at, text);
        left = r;
        Some(())
    };
    while one().is_some() {}
    rest.len() - left.len()
}

/// The values of a `<c:strCache>` or its like, whose start tag was read.
/// `skimmed` grows by the bytes the reader doesn't count.
fn read_cache(reader: &mut Reader<&[u8]>, skimmed: &mut usize) -> Result<Points, String> {
    let mut levels: Vec<Points> = Vec::new();
    let mut points = empty_points();
    let mut count = 0usize;
    let mut depth = 1;
    let mut at = 0usize;
    let mut leaf = String::new();
    let mut text = String::new();
    let numbers = |p: &mut Points, at: usize, text: &str| {
        if p.numbers.len() <= at {
            p.numbers.resize(at + 1, f64::NAN);
        }
        match text.trim().parse::<f64>() {
            Ok(n) if n.is_finite() => p.numbers[at] = n,
            _ => {
                if text != "#N/A" {
                    p.numbers[at] = 0.0;
                }
                p.texts
                    .push((u32::try_from(at).unwrap_or(u32::MAX), text.into()));
            }
        }
    };
    // The prefix of the points' tags, where some may follow.
    let mut ahead: Option<String> = None;
    loop {
        if let Some(prefix) = ahead.take() {
            let rest = reader.get_mut();
            let taken = skim_points(rest, &prefix, |at, text| numbers(&mut points, at, text));
            *rest = &rest[taken..];
            *skimmed += taken;
        }
        match reader.read_event().map_err(|e| format!("bad chart: {e}"))? {
            Event::Start(tag) => {
                depth += 1;
                leaf = local(tag.name().0).to_owned();
                text.clear();
                if leaf == "pt" {
                    at = index_of(&tag);
                }
            }
            Event::Empty(tag) => {
                let name = tag.name().0;
                if local(name) == "ptCount" {
                    count = count.max(value_of(&tag));
                    ahead = name.strip_suffix("ptCount").map(str::to_owned);
                }
            }
            Event::Text(t) => text.push_str(&unescape(&t)),
            Event::GeneralRef(r) => {
                let name: &str = &r;
                text.push_str(&unescape(&format!("&{name};")));
            }
            Event::CData(t) => text.push_str(&t),
            Event::End(tag) => {
                depth -= 1;
                let name = tag.name().0;
                match local(name) {
                    "pt" => ahead = name.strip_suffix("pt").map(str::to_owned),
                    "v" if leaf == "v" && at < sg_calc::MAX_ROWS as usize => {
                        numbers(&mut points, at, &text);
                    }
                    "formatCode" => points.code = text.as_str().into(),
                    "lvl" => levels.push(std::mem::replace(&mut points, empty_points())),
                    _ => {}
                }
                if depth == 0 {
                    break;
                }
            }
            Event::Eof => return Err("bad chart: it ends early".to_owned()),
            _ => {}
        }
    }
    if !levels.is_empty() {
        points = levels.remove(0);
        points.levels = levels;
    }
    let count = count.min(sg_calc::MAX_ROWS as usize);
    let fill = |p: &mut Points| {
        if p.numbers.len() < count {
            p.numbers.resize(count, f64::NAN);
        }
    };
    fill(&mut points);
    points.levels.iter_mut().for_each(fill);
    Ok(points)
}

fn empty_points() -> Points {
    Points {
        code: "General".into(),
        ..Points::default()
    }
}

fn index_of(tag: &quick_xml::events::BytesStart<'_>) -> usize {
    let a = crate::xml::attrs(tag);
    crate::xml::attr(&a, "idx")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

fn value_of(tag: &quick_xml::events::BytesStart<'_>) -> usize {
    let a = crate::xml::attrs(tag);
    crate::xml::attr(&a, "val")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

fn unescape(text: &str) -> String {
    quick_xml::escape::unescape(text).map_or_else(|_| text.to_owned(), |t| t.into_owned())
}

/// What reading and changing elements takes.
trait Tags {
    fn child(&self, name: &str) -> Option<&Element>;
    fn child_mut(&mut self, name: &str) -> Option<&mut Element>;
    fn elements<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element>;
    fn at(&self, path: &[&str]) -> Option<&Element>;
    fn attr(&self, name: &str) -> Option<String>;
    /// The `val` of child `name`.
    fn val(&self, name: &str) -> Option<String>;
    fn num(&self, name: &str) -> Option<f64>;
    /// A `<c:x val="1"/>`; without `val` it is on.
    fn on(&self, name: &str) -> Option<bool>;
    /// The text in it.
    fn text(&self) -> String;
    /// The first link in it.
    fn link(&self) -> Option<usize>;
    fn remove(&mut self, name: &str);
    /// Puts `element` where the schema's `order` has it, instead of the one
    /// there.
    fn put(&mut self, order: &[&str], element: Element);
}

impl Tags for Element {
    fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find_map(|n| match n {
            Node::Element(e) if e.name == name => Some(e),
            _ => None,
        })
    }

    fn child_mut(&mut self, name: &str) -> Option<&mut Element> {
        self.children.iter_mut().find_map(|n| match n {
            Node::Element(e) if e.name == name => Some(e),
            _ => None,
        })
    }

    fn elements<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> {
        self.children.iter().filter_map(move |n| match n {
            Node::Element(e) if e.name == name => Some(e),
            _ => None,
        })
    }

    fn at(&self, path: &[&str]) -> Option<&Element> {
        path.iter().try_fold(self, |e, name| e.child(name))
    }

    fn attr(&self, name: &str) -> Option<String> {
        let mut rest = self.open.as_str();
        loop {
            let eq = rest.find('=')?;
            let key = rest[..eq].trim_end();
            let key = key.rsplit(char::is_whitespace).next().unwrap_or(key);
            let value = rest[eq + 1..].trim_start();
            let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            let end = value[1..].find(quote)? + 1;
            if key == name {
                return Some(unescape(&value[1..end]));
            }
            rest = &value[end + 1..];
        }
    }

    fn val(&self, name: &str) -> Option<String> {
        self.child(name)?.attr("val")
    }

    fn num(&self, name: &str) -> Option<f64> {
        let v = self.val(name)?;
        let v = v.trim();
        let n: f64 = v.strip_suffix('%').unwrap_or(v).parse().ok()?;
        n.is_finite().then_some(n)
    }

    fn on(&self, name: &str) -> Option<bool> {
        let v = self.child(name)?.attr("val");
        Some(v.is_none_or(|v| matches!(v.as_str(), "1" | "true" | "on")))
    }

    fn text(&self) -> String {
        let mut out = String::new();
        for n in &self.children {
            match n {
                Node::Text(t) if t.starts_with("<![CDATA[") => {
                    let t = t.trim_start_matches("<![CDATA[");
                    out.push_str(t.strip_suffix("]]>").unwrap_or(t));
                }
                Node::Text(t) if !t.starts_with("<!--") => out.push_str(&unescape(t)),
                Node::Element(e) => out.push_str(&e.text()),
                _ => {}
            }
        }
        out
    }

    fn link(&self) -> Option<usize> {
        self.children.iter().find_map(|n| match n {
            Node::Link(i) => Some(*i),
            Node::Element(e) if is_reference(&e.name) => e.link(),
            _ => None,
        })
    }

    fn remove(&mut self, name: &str) {
        self.children
            .retain(|n| !matches!(n, Node::Element(e) if e.name == name));
    }

    fn put(&mut self, order: &[&str], element: Element) {
        self.remove(&element.name);
        let place = |name: &str| order.iter().position(|o| *o == name);
        let mine = place(&element.name);
        let at = self
            .children
            .iter()
            .position(|n| matches!(n, Node::Element(e) if place(&e.name) > mine));
        let at = at.unwrap_or(self.children.len());
        self.children.insert(at, Node::Element(element));
        if self.close.is_empty() {
            let name = self.open[1..]
                .split(|c: char| c.is_whitespace() || c == '/' || c == '>')
                .next()
                .unwrap_or_default()
                .to_owned();
            let open = self.open.trim_end_matches("/>").trim_end().to_owned();
            self.open = open + ">";
            self.close = format!("</{name}>");
        }
    }
}

/// The elements of a piece of XML of our own.
fn snippet(text: &str, links: &mut Vec<Link>) -> Result<Element, String> {
    let ((_, mut element, _), new) = tree(text)?;
    let by = links.len();
    shift_links(&mut element, &|i| i + by);
    links.extend(new);
    Ok(element)
}

fn shift_links(element: &mut Element, f: &dyn Fn(usize) -> usize) {
    for n in &mut element.children {
        match n {
            Node::Link(i) => *i = f(*i),
            Node::Element(e) => shift_links(e, f),
            Node::Text(_) => {}
        }
    }
}

// ----- Writing the XML -----------------------------------------------------

/// The chart's part, with `values` as what its references hold.
pub fn write(chart: &Chart, values: &[Arc<Points>]) -> String {
    let (before, root, after) = &*chart.xml;
    let mut out = String::with_capacity(8192);
    out.push_str(before);
    let prefix = prefix_of(root);
    write_element(root, &prefix, &chart.links, values, &mut out);
    out.push_str(after);
    out
}

/// Whether part `text` says all `chart` does, its references holding
/// `values`: then it can stay as it was written.
pub(crate) fn says(text: &str, chart: &Chart, values: &[Arc<Points>]) -> bool {
    let Ok((xml, links)) = tree(text) else {
        return false;
    };
    let none = Points::default();
    xml == *chart.xml
        && links.len() == chart.links.len()
        && links
            .iter()
            .zip(chart.links.iter())
            .enumerate()
            .all(|(i, (was, now))| {
                let value = values.get(i).map_or(&none, |v| &**v);
                let saved = was.saved.as_deref().unwrap_or(&none);
                was.formula == now.formula && (was.used == Use::Text || same_points(saved, value))
            })
}

fn same_points(a: &Points, b: &Points) -> bool {
    let number = |(a, b): (&f64, &f64)| a == b || a.is_nan() && b.is_nan();
    // `mmm\-yy` and `mmm-yy` are the same format.
    let same_code = a.code.replace('\\', "") == b.code.replace('\\', "");
    a.len() == b.len()
        && a.numbers.iter().zip(&b.numbers).all(number)
        && a.texts == b.texts
        && (same_code || &*a.code == "General" || a.is_empty())
        && a.levels.len() == b.levels.len()
        && a.levels
            .iter()
            .zip(&b.levels)
            .all(|(a, b)| same_points(a, b))
}

/// What a chart of the newer format (`cx:`) is.
pub(crate) fn newer_kind(text: &str) -> &'static str {
    let id = text
        .split("layoutId=\"")
        .nth(1)
        .and_then(|t| t.split('"').next());
    match id {
        Some("waterfall") => "Waterfall chart",
        Some("treemap") => "Treemap chart",
        Some("sunburst") => "Sunburst chart",
        Some("funnel") => "Funnel chart",
        Some("boxWhisker") => "Box and whisker chart",
        Some("regionMap") => "Map chart",
        Some("clusteredColumn" | "paretoLine") => "Histogram chart",
        _ => "Chart of another type",
    }
}

/// The prefix the chart's elements have: `c:`, or nothing.
fn prefix_of(root: &Element) -> String {
    let name = root.open[1..]
        .split(|c: char| c.is_whitespace() || c == '>' || c == '/')
        .next()
        .unwrap_or_default();
    match name.split_once(':') {
        Some((prefix, _)) => format!("{prefix}:"),
        None => String::new(),
    }
}

fn write_element(
    e: &Element,
    prefix: &str,
    links: &[Link],
    values: &[Arc<Points>],
    out: &mut String,
) {
    out.push_str(&e.open);
    for n in &e.children {
        match n {
            Node::Text(t) => out.push_str(t),
            Node::Element(e) => write_element(e, prefix, links, values, out),
            Node::Link(i) => {
                if let Some(link) = links.get(*i) {
                    write_link(link, values.get(*i).map(|p| &**p), prefix, out);
                }
            }
        }
    }
    out.push_str(&e.close);
}

fn write_link(link: &Link, points: Option<&Points>, p: &str, out: &mut String) {
    if link.used == Use::Text {
        out.push_str(&escape(&link.formula));
        return;
    }
    let points = points.filter(|v| !v.is_empty() || v.hidden);
    let kind = match (&link.open, points) {
        (Some(kind), _) => kind.to_string(),
        (None, Some(v)) => match link.used {
            Use::Name => "strRef",
            Use::Categories if !v.levels.is_empty() => "multiLvlStrRef",
            Use::Categories if !v.all_numbers() => "strRef",
            _ => "numRef",
        }
        .to_owned(),
        (None, None) if link.used == Use::Values => "numRef".to_owned(),
        (None, None) => "strRef".to_owned(),
    };
    if link.open.is_none() {
        let _ = write!(out, "<{p}{kind}>");
    }
    let _ = write!(out, "<{p}f>{}</{p}f>", escape(&link.formula));
    if let Some(v) = points {
        let format = NumberFormat::parse(&v.code);
        let text = |v: &Points, i: usize, n: f64| match v.text(i) {
            Some(t) => Some(t.to_string()),
            None if n.is_nan() => None,
            None => Some(format.format_number(n).text),
        };
        let strings = |v: &Points, out: &mut String| {
            for (i, n) in v.numbers.iter().enumerate() {
                if let Some(t) = text(v, i, *n).filter(|t| !t.is_empty()) {
                    let _ = write!(
                        out,
                        "<{p}pt idx=\"{i}\"><{p}v>{}</{p}v></{p}pt>",
                        escape(&t)
                    );
                }
            }
        };
        let count = format!("<{p}ptCount val=\"{}\"/>", v.len());
        match kind.as_str() {
            "numRef" => {
                let _ = write!(
                    out,
                    "<{p}numCache><{p}formatCode>{}</{p}formatCode>{count}",
                    escape(&v.code)
                );
                for (i, n) in v.numbers.iter().enumerate() {
                    if !n.is_nan() {
                        let _ = write!(out, "<{p}pt idx=\"{i}\"><{p}v>{n}</{p}v></{p}pt>");
                    } else if v.is_na(i) {
                        let _ = write!(out, "<{p}pt idx=\"{i}\"><{p}v>#N/A</{p}v></{p}pt>");
                    }
                }
                let _ = write!(out, "</{p}numCache>");
            }
            "strRef" => {
                let _ = write!(out, "<{p}strCache>{count}");
                strings(v, out);
                let _ = write!(out, "</{p}strCache>");
            }
            _ => {
                let _ = write!(out, "<{p}multiLvlStrCache>{count}");
                for level in std::iter::once(v).chain(&v.levels) {
                    let _ = write!(out, "<{p}lvl>");
                    strings(level, out);
                    let _ = write!(out, "</{p}lvl>");
                }
                let _ = write!(out, "</{p}multiLvlStrCache>");
            }
        }
    }
    if link.open.is_none() {
        let _ = write!(out, "</{p}{kind}>");
    }
}

// ----- What it describes ---------------------------------------------------

/// What we don't draw, by the name of its element in the plot area.
fn unknown_kind(name: &str) -> Option<&'static str> {
    Some(match name {
        "areaChart" => "Area chart",
        "area3DChart" => "3-D area chart",
        "bar3DChart" => "3-D column or bar chart",
        "bubbleChart" => "Bubble chart",
        "doughnutChart" => "Doughnut chart",
        "line3DChart" => "3-D line chart",
        "ofPieChart" => "Pie of pie chart",
        "pie3DChart" => "3-D pie chart",
        "radarChart" => "Radar chart",
        "stockChart" => "Stock chart",
        "surfaceChart" | "surface3DChart" => "Surface chart",
        n if n.ends_with("Chart") => "Chart of another type",
        _ => return None,
    })
}

fn describe(root: &Element, links: &[Link], theme: &ChartTheme) -> Spec {
    let mut spec = Spec {
        theme: theme.clone(),
        visible_only: true,
        plain: root.child("spPr").is_none() && root.child("AlternateContent").is_none(),
        rounded: root.on("roundedCorners").unwrap_or(false),
        ..Spec::default()
    };
    let t = &theme.colors;
    spec.area = look(root, t);
    spec.style = text_style(root.child("txPr"), t);
    let Some(chart) = root.child("chart") else {
        spec.unknown = Some("Chart of another type");
        return spec;
    };
    if let Some(v) = chart.on("plotVisOnly") {
        spec.visible_only = v;
    }
    spec.blanks = match chart.val("dispBlanksAs").as_deref() {
        Some("zero") => Blanks::Zero,
        Some("span") => Blanks::Span,
        Some("gap") => Blanks::Gap,
        _ => Blanks::Zero,
    };
    spec.na_is_blank = find(chart, "dispNaAsBlank")
        .is_some_and(|e| !matches!(e.attr("val").as_deref(), Some("0" | "false")));
    spec.title = chart.child("title").map(|e| title(e, t));
    spec.legend = chart.child("legend").map(|e| legend(e, t));
    let Some(plot) = chart.child("plotArea") else {
        spec.unknown = Some("Chart of another type");
        return spec;
    };
    spec.plot = look(plot, t);
    spec.plot_layout = layout(plot);
    for n in &plot.children {
        let Node::Element(e) = n else { continue };
        match e.name.as_str() {
            "barChart" | "lineChart" | "pieChart" | "scatterChart" => {
                spec.groups.push(group(e, links, t));
            }
            "catAx" | "dateAx" | "valAx" | "serAx" => spec.axes.push(axis(e, t)),
            name => spec.unknown = spec.unknown.or(unknown_kind(name)),
        }
    }
    // With one series and no title said either way, its name is the title.
    let series = spec.series().count();
    let deleted = chart.on("autoTitleDeleted").unwrap_or(false);
    if spec.title.is_none() && !deleted && series == 1 && spec.unknown.is_none() {
        let named = spec.series().next().is_some_and(|s| s.name != Source::None);
        spec.title = named.then(Title::default);
    }
    spec
}

/// The first element called `name` anywhere in `e`.
fn find<'a>(e: &'a Element, name: &str) -> Option<&'a Element> {
    e.children.iter().find_map(|n| match n {
        Node::Element(e) if e.name == name => Some(e),
        Node::Element(e) => find(e, name),
        _ => None,
    })
}

type Colors = sg_calc::style::ThemeColors;

fn look(e: &Element, t: &Colors) -> Look {
    let Some(sp) = e.child("spPr") else {
        return Look::default();
    };
    Look {
        fill: paint(sp, t),
        line: stroke(sp.child("ln"), t),
    }
}

fn stroke(ln: Option<&Element>, t: &Colors) -> Stroke {
    let Some(ln) = ln else {
        return Stroke::default();
    };
    let width = ln.attr("w").and_then(|w| w.parse::<f64>().ok());
    Stroke {
        paint: paint(ln, t),
        width: width.map(|w| w / 12_700.0).filter(|w| w.is_finite()),
        dash: match ln.val("prstDash").as_deref() {
            Some("dot" | "sysDot") => Dash::Dot,
            Some("dash" | "sysDash") => Dash::Dash,
            Some("lgDash") => Dash::LongDash,
            Some("dashDot" | "sysDashDot" | "lgDashDot" | "sysDashDotDot" | "lgDashDotDot") => {
                Dash::DashDot
            }
            _ => Dash::Solid,
        },
    }
}

/// The fill among an element's children.
fn paint(e: &Element, t: &Colors) -> Paint {
    for n in &e.children {
        let Node::Element(f) = n else { continue };
        match f.name.as_str() {
            "noFill" => return Paint::None,
            "solidFill" => return color(f, t).map_or(Paint::Auto, Paint::Solid),
            "gradFill" => {
                // As one color between its ends.
                let stops: Vec<Ink> = f
                    .child("gsLst")
                    .into_iter()
                    .flat_map(|l| l.elements("gs"))
                    .filter_map(|g| color(g, t))
                    .collect();
                let (Some(a), Some(b)) = (stops.first(), stops.last()) else {
                    return Paint::Auto;
                };
                return Paint::Solid(Ink {
                    rgb: mix(a.rgb, b.rgb),
                    neutral: a.neutral && b.neutral,
                    alpha: (a.alpha + b.alpha) / 2.0,
                });
            }
            "pattFill" => {
                let of = |n: &str| f.child(n).and_then(|c| color(c, t));
                return match (of("fgClr"), of("bgClr")) {
                    (Some(a), Some(b)) => Paint::Solid(Ink {
                        rgb: mix(a.rgb, b.rgb),
                        ..a
                    }),
                    (Some(a), None) => Paint::Solid(a),
                    _ => Paint::Auto,
                };
            }
            _ => {}
        }
    }
    Paint::Auto
}

fn channels(rgb: u32) -> [f64; 3] {
    [16, 8, 0].map(|s| f64::from((rgb >> s) & 0xFF))
}

fn packed(c: [f64; 3]) -> u32 {
    let byte = |v: f64| v.round().clamp(0.0, 255.0) as u32;
    (byte(c[0]) << 16) | (byte(c[1]) << 8) | byte(c[2])
}

fn mix(a: u32, b: u32) -> u32 {
    let (a, b) = (channels(a), channels(b));
    packed([0, 1, 2].map(|i| (a[i] + b[i]) / 2.0))
}

/// The color in `e` (`<a:srgbClr>`, `<a:schemeClr>`, ...).
fn color(e: &Element, t: &Colors) -> Option<Ink> {
    let hex = |v: String| u32::from_str_radix(v.trim_start_matches('#'), 16).ok();
    let (c, rgb, neutral) = e.children.iter().find_map(|n| {
        let Node::Element(c) = n else { return None };
        let val = c.attr("val");
        Some(match c.name.as_str() {
            "srgbClr" => (c, hex(val?)? & 0xFF_FFFF, false),
            "sysClr" => {
                let text = val.as_deref() == Some("windowText");
                let rgb = c.attr("lastClr").and_then(hex);
                (c, rgb.unwrap_or(if text { 0 } else { 0xFF_FFFF }), true)
            }
            "schemeClr" => {
                let name = val?;
                let slot = match name.as_str() {
                    "tx1" | "dk1" => 0,
                    "bg1" | "lt1" => 1,
                    "tx2" | "dk2" => 2,
                    "bg2" | "lt2" => 3,
                    "hlink" => 10,
                    "folHlink" => 11,
                    a => 3 + a.strip_prefix("accent")?.parse::<usize>().ok()?.clamp(1, 6),
                };
                (c, *t.0.get(slot)?, slot < 2)
            }
            "prstClr" => (c, named_color(&val?), false),
            "scrgbClr" => {
                let part = |k: &str| {
                    let v = c
                        .attr(k)
                        .and_then(|v| v.trim_end_matches('%').parse::<f64>().ok());
                    let v = v.unwrap_or(0.0) / 100_000.0;
                    // Linear light to sRGB.
                    255.0
                        * if v <= 0.003_130_8 {
                            v * 12.92
                        } else {
                            1.055 * v.powf(1.0 / 2.4) - 0.055
                        }
                };
                (c, packed([part("r"), part("g"), part("b")]), false)
            }
            _ => return None,
        })
    })?;
    let mut ink = Ink {
        rgb,
        neutral,
        alpha: 1.0,
    };
    for n in &c.children {
        let Node::Element(m) = n else { continue };
        let Some(v) = m.attr("val").and_then(|v| share(&v)) else {
            continue;
        };
        let (h, s, l) = hsl(ink.rgb);
        match m.name.as_str() {
            "alpha" => ink.alpha = v.clamp(0.0, 1.0) as f32,
            "lumMod" => ink.rgb = from_hsl(h, s, l * v),
            "lumOff" => ink.rgb = from_hsl(h, s, l + v),
            "satMod" => ink.rgb = from_hsl(h, s * v, l),
            "tint" => ink.rgb = packed(channels(ink.rgb).map(|c| 255.0 - (255.0 - c) * v)),
            "shade" => ink.rgb = packed(channels(ink.rgb).map(|c| c * v)),
            _ => {}
        }
    }
    Some(ink)
}

/// `65000` or `65%`, as a share.
fn share(v: &str) -> Option<f64> {
    let v = v.trim();
    let n = match v.strip_suffix('%') {
        Some(p) => p.parse::<f64>().ok()? / 100.0,
        None => v.parse::<f64>().ok()? / 100_000.0,
    };
    n.is_finite().then_some(n)
}

fn named_color(name: &str) -> u32 {
    match name {
        "white" => 0xFF_FFFF,
        "red" => 0xFF_0000,
        "green" => 0x00_8000,
        "blue" => 0x00_00FF,
        "yellow" => 0xFF_FF00,
        "orange" => 0xFF_A500,
        "gray" | "grey" => 0x80_8080,
        "lightGray" | "ltGray" => 0xD3_D3D3,
        "darkGray" | "dkGray" => 0xA9_A9A9,
        "purple" => 0x80_0080,
        "cyan" | "aqua" => 0x00_FFFF,
        "magenta" | "fuchsia" => 0xFF_00FF,
        "navy" => 0x00_0080,
        "teal" => 0x00_8080,
        "maroon" => 0x80_0000,
        "silver" => 0xC0_C0C0,
        "brown" => 0xA5_2A2A,
        _ => 0,
    }
}

fn hsl(rgb: u32) -> (f64, f64, f64) {
    let [r, g, b] = channels(rgb).map(|c| c / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d <= f64::EPSILON {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

fn from_hsl(h: f64, s: f64, l: f64) -> u32 {
    let (s, l) = (s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let part = |t: f64| {
        let t = t.rem_euclid(1.0);
        let v = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        v * 255.0
    };
    packed([part(h + 1.0 / 3.0), part(h), part(h - 1.0 / 3.0)])
}

/// The style of a `<c:txPr>` or `<c:rich>`.
fn text_style(e: Option<&Element>, t: &Colors) -> TextStyle {
    let Some(e) = e else {
        return TextStyle::default();
    };
    let mut style = e
        .at(&["p", "pPr", "defRPr"])
        .map_or_else(TextStyle::default, |r| run_style(r, t));
    if let Some(body) = e.child("bodyPr") {
        let rot = body.attr("rot").and_then(|r| r.parse::<f64>().ok());
        let turned = match body.attr("vert").as_deref() {
            Some("vert270") => Some(-90.0),
            Some("vert") => Some(90.0),
            _ => None,
        };
        // -1000 degrees: as it fits.
        let rot = rot.map(|r| r / 60_000.0).filter(|r| r.abs() <= 90.0);
        style.turn = turned.or(rot);
    }
    style
}

fn run_style(r: &Element, t: &Colors) -> TextStyle {
    let flag = |k: &str| r.attr(k).map(|v| matches!(v.as_str(), "1" | "true"));
    let size = r.attr("sz").and_then(|v| v.parse::<f64>().ok());
    TextStyle {
        size: size.map(|s| (s / 100.0).clamp(1.0, 400.0)),
        bold: flag("b"),
        italic: flag("i"),
        ink: match paint(r, t) {
            Paint::Solid(ink) => Some(ink),
            _ => None,
        },
        font: r
            .child("latin")
            .and_then(|l| l.attr("typeface"))
            .filter(|f| !f.starts_with('+') && !f.is_empty())
            .map(Arc::from),
        turn: None,
    }
}

fn layout(e: &Element) -> Option<Layout> {
    let m = e.at(&["layout", "manualLayout"])?;
    let edge = |mode: &str| m.val(mode).as_deref() == Some("edge");
    let at = |k: &str, mode: &str| m.num(k).filter(|_| edge(mode));
    Some(Layout {
        x: at("x", "xMode"),
        y: at("y", "yMode"),
        w: m.num("w"),
        h: m.num("h"),
        inner: m.val("layoutTarget").as_deref() == Some("inner"),
    })
}

fn title(e: &Element, t: &Colors) -> Title {
    let mut style = text_style(e.child("txPr"), t);
    let text = match e.child("tx") {
        None => Source::None,
        Some(tx) => match (tx.link(), tx.child("rich")) {
            (Some(i), _) => Source::Link(i),
            (None, Some(rich)) => {
                let turn = style.turn;
                let outer = text_style(Some(rich), t);
                style = outer.over(&style);
                style.turn = outer.turn.or(turn);
                let runs = rich.elements("p").flat_map(|p| {
                    let runs = p.elements("r").chain(p.elements("fld"));
                    runs.filter_map(|r| r.child("rPr"))
                });
                if let Some(first) = runs.map(|r| run_style(r, t)).next() {
                    let turn = style.turn;
                    style = first.over(&style);
                    style.turn = turn;
                }
                let lines: Vec<String> = rich
                    .elements("p")
                    .map(|p| {
                        let mut line = String::new();
                        for n in &p.children {
                            match n {
                                Node::Element(r) if r.name == "r" || r.name == "fld" => {
                                    line.push_str(
                                        &r.child("t").map(Element::text).unwrap_or_default(),
                                    );
                                }
                                Node::Element(r) if r.name == "br" => line.push('\n'),
                                _ => {}
                            }
                        }
                        line
                    })
                    .collect();
                Source::Text(lines.join("\n").into())
            }
            _ => Source::None,
        },
    };
    Title {
        text,
        style,
        look: look(e, t),
        overlay: e.on("overlay").unwrap_or(false),
        layout: layout(e),
    }
}

fn legend(e: &Element, t: &Colors) -> Legend {
    Legend {
        side: match e.val("legendPos").as_deref() {
            Some("l") => Side::Left,
            Some("t") => Side::Top,
            Some("b") => Side::Bottom,
            Some("tr") => Side::TopRight,
            _ => Side::Right,
        },
        overlay: e.on("overlay").unwrap_or(false),
        style: text_style(e.child("txPr"), t),
        look: look(e, t),
        layout: layout(e),
        without: e
            .elements("legendEntry")
            .filter(|l| l.on("delete") == Some(true))
            .filter_map(|l| as_u32(l.num("idx")?))
            .collect(),
    }
}

fn as_u32(n: f64) -> Option<u32> {
    (n >= 0.0 && n <= f64::from(u32::MAX)).then_some(n as u32)
}

fn group(e: &Element, links: &[Link], t: &Colors) -> Group {
    let kind = match e.name.as_str() {
        "barChart" if e.val("barDir").as_deref() == Some("bar") => Kind::Bar,
        "barChart" => Kind::Column,
        "lineChart" => Kind::Line,
        "pieChart" => Kind::Pie,
        _ => Kind::Scatter,
    };
    let style = e.val("scatterStyle");
    let shared = e.child("dLbls").map(|l| labels(l, t));
    let mut series: Vec<Series> = e
        .elements("ser")
        .map(|s| {
            let mut s = one_series(s, links, t);
            if s.1 {
                // It says nothing of labels: the group's.
                s.0.labels = shared.clone().unwrap_or_default();
            }
            s.0
        })
        .collect();
    series.sort_by_key(|s| s.order);
    Group {
        kind,
        grouping: match e.val("grouping").as_deref() {
            Some("stacked") => Grouping::Stacked,
            Some("percentStacked") => Grouping::Percent,
            _ => Grouping::Plain,
        },
        vary: e.on("varyColors").unwrap_or(kind == Kind::Pie),
        gap: e.num("gapWidth").unwrap_or(150.0).clamp(0.0, 500.0),
        overlap: e.num("overlap").unwrap_or(0.0).clamp(-100.0, 100.0),
        markers: match kind {
            Kind::Line => e.on("marker").unwrap_or(false),
            _ => !matches!(style.as_deref(), Some("line" | "smooth" | "none")),
        },
        joined: true,
        start: e.num("firstSliceAng").unwrap_or(0.0),
        series,
        axes: e
            .elements("axId")
            .filter_map(|a| a.attr("val")?.parse().ok())
            .collect(),
    }
}

fn source(e: Option<&Element>, links: &[Link]) -> Source {
    let Some(e) = e else {
        return Source::None;
    };
    if let Some(i) = e.link().filter(|i| *i < links.len()) {
        return Source::Link(i);
    }
    if let Some(v) = e.child("v") {
        return Source::Text(v.text().into());
    }
    for (name, numbers) in [("numLit", true), ("strLit", false)] {
        let Some(lit) = e.child(name) else { continue };
        let count = lit.num("ptCount").and_then(as_u32).unwrap_or(0);
        let count = count.min(sg_calc::MAX_ROWS) as usize;
        let mut p = empty_points();
        p.numbers = vec![f64::NAN; count];
        if let Some(code) = lit.child("formatCode") {
            p.code = code.text().into();
        }
        for pt in lit.elements("pt") {
            let at = pt.attr("idx").and_then(|i| i.parse::<usize>().ok());
            let Some(at) = at.filter(|at| *at < count) else {
                continue;
            };
            let text = pt.child("v").map(Element::text).unwrap_or_default();
            match text.trim().parse::<f64>() {
                Ok(n) if numbers && n.is_finite() => p.numbers[at] = n,
                _ => {
                    p.numbers[at] = 0.0;
                    p.texts
                        .push((u32::try_from(at).unwrap_or(u32::MAX), text.into()));
                }
            }
        }
        p.texts.sort_by_key(|t| t.0);
        return Source::Values(Arc::new(p));
    }
    Source::None
}

/// A series, and whether it says nothing of labels.
fn one_series(e: &Element, links: &[Link], t: &Colors) -> (Series, bool) {
    let int = |k: &str| e.num(k).and_then(as_u32);
    let points = e
        .elements("dPt")
        .filter_map(|p| {
            Some(PointLook {
                at: as_u32(p.num("idx")?)?,
                look: look(p, t),
                marker: p.child("marker").map(|m| marker(m, t)),
                out: p.num("explosion"),
            })
        })
        .collect();
    let of = |a: &str, b: &str| source(e.child(a).or_else(|| e.child(b)), links);
    let series = Series {
        index: int("idx").unwrap_or(0),
        order: int("order").unwrap_or(0),
        name: source(e.child("tx"), links),
        cats: of("cat", "xVal"),
        vals: of("val", "yVal"),
        look: look(e, t),
        marker: e
            .child("marker")
            .map_or(Marker::default(), |m| marker(m, t)),
        points,
        labels: e.child("dLbls").map(|l| labels(l, t)).unwrap_or_default(),
        smooth: e.on("smooth").unwrap_or(false),
        invert: e.on("invertIfNegative").unwrap_or(false),
        out: e.num("explosion").unwrap_or(0.0),
    };
    (series, e.child("dLbls").is_none())
}

fn marker(e: &Element, t: &Colors) -> Marker {
    let symbol = e.val("symbol");
    Marker {
        symbol: match symbol.as_deref() {
            None | Some("auto") => None,
            Some("none") => Some(None),
            Some(name) => Some(Some(match name {
                "square" => Symbol::Square,
                "diamond" => Symbol::Diamond,
                "triangle" => Symbol::Triangle,
                "x" => Symbol::X,
                "star" => Symbol::Star,
                "plus" => Symbol::Plus,
                "dash" => Symbol::Dash,
                "dot" => Symbol::Dot,
                _ => Symbol::Circle,
            })),
        },
        size: e.num("size").map(|s| s.clamp(2.0, 72.0)),
        look: look(e, t),
    }
}

fn labels(e: &Element, t: &Colors) -> Labels {
    if e.on("delete") == Some(true) {
        return Labels::default();
    }
    let on = |k: &str| e.on(k).unwrap_or(false);
    let own_code = e
        .child("numFmt")
        .filter(|f| !matches!(f.attr("sourceLinked").as_deref(), Some("1" | "true")))
        .and_then(|f| f.attr("formatCode"));
    Labels {
        value: on("showVal"),
        category: on("showCatName"),
        series: on("showSerName"),
        percent: on("showPercent"),
        place: match e.val("dLblPos").as_deref() {
            Some("ctr") => LabelPlace::Center,
            Some("inEnd") => LabelPlace::InsideEnd,
            Some("inBase") => LabelPlace::InsideBase,
            Some("outEnd") => LabelPlace::OutsideEnd,
            Some("t") => LabelPlace::Above,
            Some("b") => LabelPlace::Below,
            Some("l") => LabelPlace::Left,
            Some("r") => LabelPlace::Right,
            _ => LabelPlace::Auto,
        },
        code: own_code.map(Arc::from),
        separator: e.child("separator").map(|s| s.text().into()),
        style: text_style(e.child("txPr"), t),
        without: e
            .elements("dLbl")
            .filter(|l| l.on("delete") == Some(true))
            .filter_map(|l| as_u32(l.num("idx")?))
            .collect(),
    }
}

fn unit(name: Option<String>) -> Option<Unit> {
    match name.as_deref() {
        Some("days") => Some(Unit::Days),
        Some("months") => Some(Unit::Months),
        Some("years") => Some(Unit::Years),
        _ => None,
    }
}

fn axis(e: &Element, t: &Colors) -> Axis {
    let scaling = |k: &str| e.child("scaling").and_then(|s| s.num(k));
    let id = |k: &str| e.val(k).and_then(|v| v.parse().ok()).unwrap_or(0);
    let grid = |k: &str| {
        let lines = e.child(k)?;
        Some(stroke(lines.at(&["spPr", "ln"]), t))
    };
    let code = e
        .child("numFmt")
        .filter(|f| !matches!(f.attr("sourceLinked").as_deref(), Some("1" | "true")))
        .and_then(|f| f.attr("formatCode"));
    let skip = |k: &str| e.num(k).and_then(as_u32).filter(|n| *n > 0);
    let divide = match e.at(&["dispUnits"]) {
        None => None,
        Some(u) => u.num("custUnit").or_else(|| {
            Some(match u.val("builtInUnit")?.as_str() {
                "hundreds" => 1e2,
                "thousands" => 1e3,
                "tenThousands" => 1e4,
                "hundredThousands" => 1e5,
                "millions" => 1e6,
                "tenMillions" => 1e7,
                "hundredMillions" => 1e8,
                "billions" => 1e9,
                "trillions" => 1e12,
                _ => return None,
            })
        }),
    };
    Axis {
        id: id("axId"),
        kind: match e.name.as_str() {
            "dateAx" => AxisKind::Date,
            "valAx" => AxisKind::Value,
            _ => AxisKind::Category(e.on("auto").unwrap_or(false)),
        },
        deleted: e.on("delete").unwrap_or(false),
        side: match e.val("axPos").as_deref() {
            Some("l") => Side::Left,
            Some("r") => Side::Right,
            Some("t") => Side::Top,
            _ => Side::Bottom,
        },
        reversed: e
            .child("scaling")
            .and_then(|s| s.val("orientation"))
            .as_deref()
            == Some("maxMin"),
        min: scaling("min"),
        max: scaling("max"),
        major: e.num("majorUnit").filter(|u| *u > 0.0),
        log: scaling("logBase").filter(|b| *b > 1.0),
        title: e.child("title").map(|e| title(e, t)),
        grid: grid("majorGridlines"),
        minor_grid: grid("minorGridlines"),
        code: code.map(Arc::from),
        ticks: match e.val("majorTickMark").as_deref() {
            Some("none") => Ticks::None,
            Some("in") => Ticks::In,
            Some("cross") => Ticks::Cross,
            // Excel's, whatever the standard says.
            _ => Ticks::Out,
        },
        labels: match e.val("tickLblPos").as_deref() {
            Some("none") => AxisLabels::None,
            Some("low") => AxisLabels::Low,
            Some("high") => AxisLabels::High,
            _ => AxisLabels::NextTo,
        },
        look: look(e, t),
        style: text_style(e.child("txPr"), t),
        crosses: match e.val("crosses").as_deref() {
            Some("min") => Crossing::Min,
            Some("max") => Crossing::Max,
            _ => Crossing::Auto,
        },
        crosses_at: e.num("crossesAt"),
        other: id("crossAx"),
        between: e.val("crossBetween").as_deref() != Some("midCat"),
        label_skip: skip("tickLblSkip"),
        tick_skip: skip("tickMarkSkip"),
        base: unit(e.val("baseTimeUnit")),
        major_unit: unit(e.val("majorTimeUnit")),
        divide: divide.filter(|d| *d > 0.0),
    }
}

// ----- Editing -------------------------------------------------------------

/// A name or title someone gave.
#[derive(Debug, Clone, PartialEq)]
pub enum Named {
    Text(String),
    /// A reference, without `=`.
    Cells(String),
    /// What Excel gives it: a title without a text of its own.
    Auto,
}

/// A series as someone wants it.
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesChange {
    /// The one it was ([`Series::index`]); `None`: a new one.
    pub index: Option<u32>,
    pub name: Option<Named>,
    /// References, without `=`. `Err`: what it had, which isn't one.
    pub cats: Option<String>,
    pub vals: Option<String>,
    /// Leaves its categories or values as they are (typed into the file).
    pub keep_cats: bool,
    pub keep_vals: bool,
}

/// A change to a chart.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    /// `None`: no title.
    Title(Option<Named>),
    /// The title of an axis, by its id.
    AxisTitle(u32, Option<Named>),
    Legend(Option<Side>),
    /// Every series, in the order they are to have.
    Series(Vec<SeriesChange>),
}

const CHART_ORDER: [&str; 13] = [
    "title",
    "autoTitleDeleted",
    "pivotFmts",
    "view3D",
    "floor",
    "sideWall",
    "backWall",
    "plotArea",
    "legend",
    "plotVisOnly",
    "dispBlanksAs",
    "showDLblsOverMax",
    "extLst",
];
const AXIS_ORDER: [&str; 13] = [
    "axId",
    "scaling",
    "delete",
    "axPos",
    "majorGridlines",
    "minorGridlines",
    "title",
    "numFmt",
    "majorTickMark",
    "minorTickMark",
    "tickLblPos",
    "spPr",
    "txPr",
];
const SERIES_ORDER: [&str; 21] = [
    "idx",
    "order",
    "tx",
    "spPr",
    "invertIfNegative",
    "pictureOptions",
    "marker",
    "explosion",
    "dPt",
    "dLbls",
    "trendline",
    "errBars",
    "cat",
    "xVal",
    "val",
    "yVal",
    "smooth",
    "shape",
    "bubbleSize",
    "bubble3D",
    "extLst",
];
const LEGEND_ORDER: [&str; 7] = [
    "legendPos",
    "legendEntry",
    "layout",
    "overlay",
    "spPr",
    "txPr",
    "extLst",
];
const TITLE_ORDER: [&str; 6] = ["tx", "layout", "overlay", "spPr", "txPr", "extLst"];

/// `chart` after `edit`.
pub fn edit(chart: &Chart, edit: &Edit) -> Result<Chart, String> {
    let (before, mut root, after) = (*chart.xml).clone();
    let mut links = chart.links.to_vec();
    let ns = Names::of(&root);
    let body = root.child_mut("chart").ok_or("the chart has no contents")?;
    match edit {
        Edit::Title(text) => {
            match text {
                None => body.remove("title"),
                Some(text) => {
                    let title = titled(body.child("title"), text, &ns, None, &mut links)?;
                    body.put(&CHART_ORDER, title);
                }
            }
            let deleted = u8::from(text.is_none());
            let flag = ns.element(
                &format!("<c:autoTitleDeleted val=\"{deleted}\"/>"),
                &mut links,
            )?;
            body.put(&CHART_ORDER, flag);
        }
        Edit::AxisTitle(id, text) => {
            let plot = body.child_mut("plotArea").ok_or("the chart has no plot")?;
            let id = id.to_string();
            let axis = plot.children.iter_mut().find_map(|n| match n {
                Node::Element(e) if e.name.ends_with("Ax") && e.val("axId") == Some(id.clone()) => {
                    Some(e)
                }
                _ => None,
            });
            let axis = axis.ok_or("the chart has no such axis")?;
            match text {
                None => axis.remove("title"),
                Some(text) => {
                    let upright = matches!(axis.val("axPos").as_deref(), Some("l" | "r"));
                    let title = titled(axis.child("title"), text, &ns, Some(upright), &mut links)?;
                    axis.put(&AXIS_ORDER, title);
                }
            }
        }
        Edit::Legend(None) => body.remove("legend"),
        Edit::Legend(Some(side)) => {
            let pos = match side {
                Side::Left => "l",
                Side::Top => "t",
                Side::Right => "r",
                Side::Bottom => "b",
                Side::TopRight => "tr",
            };
            let pos = ns.element(&format!("<c:legendPos val=\"{pos}\"/>"), &mut links)?;
            match body.child_mut("legend") {
                Some(legend) => {
                    // Where it was put by hand was for the old side.
                    legend.remove("layout");
                    legend.put(&LEGEND_ORDER, pos);
                }
                None => {
                    let mut legend = ns.element(&legend_xml("b"), &mut links)?;
                    legend.put(&LEGEND_ORDER, pos);
                    body.put(&CHART_ORDER, legend);
                }
            }
        }
        Edit::Series(list) => change_series(body, list, chart, &ns, &mut links)?,
    }
    Ok(rebuilt((before, root, after), links, chart))
}

/// The chart made of changed XML: links nothing uses any more go.
fn rebuilt(mut xml: Xml, links: Vec<Link>, old: &Chart) -> Chart {
    let mut used: Vec<usize> = Vec::new();
    fn collect(e: &Element, used: &mut Vec<usize>) {
        for n in &e.children {
            match n {
                Node::Link(i) => used.push(*i),
                Node::Element(e) => collect(e, used),
                Node::Text(_) => {}
            }
        }
    }
    collect(&xml.1, &mut used);
    let mut now: Vec<Link> = Vec::with_capacity(used.len());
    let mut place: Vec<usize> = vec![0; links.len()];
    for i in &used {
        if let Some(link) = links.get(*i) {
            place[*i] = now.len();
            now.push(link.clone());
        }
    }
    shift_links(&mut xml.1, &|i| place.get(i).copied().unwrap_or(0));
    let spec = describe(&xml.1, &now, &old.spec.theme);
    Chart::new(xml, now, spec, old.part.clone())
}

/// The prefixes a chart writes its elements with.
struct Names {
    chart: String,
    /// What declares ours where the root doesn't.
    declare: String,
    /// DrawingML's.
    draw: String,
}

impl Names {
    fn of(root: &Element) -> Names {
        let chart = prefix_of(root);
        let ns = "http://schemas.openxmlformats.org/drawingml/2006/main";
        let at = root.open.find(&format!("=\"{ns}\""));
        let bound = at.and_then(|at| {
            let key = root.open[..at].rsplit(char::is_whitespace).next()?;
            Some(match key.strip_prefix("xmlns:") {
                Some(prefix) => format!("{prefix}:"),
                None => String::new(),
            })
        });
        match bound {
            Some(draw) => Names {
                chart,
                declare: String::new(),
                draw,
            },
            None => Names {
                chart,
                declare: format!(" xmlns:a=\"{ns}\""),
                draw: "a:".to_owned(),
            },
        }
    }

    /// Our XML (written with `c:` and `a:`) with the chart's prefixes.
    fn element(&self, text: &str, links: &mut Vec<Link>) -> Result<Element, String> {
        let mut text = text.to_owned();
        if !self.declare.is_empty() && text.contains("<a:") {
            let end = text.find(['>', '/', ' ']).unwrap_or(text.len());
            text.insert_str(end, &self.declare);
        }
        if self.draw != "a:" {
            text = text
                .replace("<a:", &format!("<{}", self.draw))
                .replace("</a:", &format!("</{}", self.draw));
        }
        if self.chart != "c:" {
            text = text
                .replace("<c:", &format!("<{}", self.chart))
                .replace("</c:", &format!("</{}", self.chart));
        }
        snippet(&text, links)
    }
}

/// `old` (or a new title, as Excel makes them) saying `text`; `upright`:
/// an axis' title, along a vertical axis or not.
fn titled(
    old: Option<&Element>,
    text: &Named,
    ns: &Names,
    upright: Option<bool>,
    links: &mut Vec<Link>,
) -> Result<Element, String> {
    let mut title = match old {
        Some(old) => old.clone(),
        None => ns.element(&title_xml(upright), links)?,
    };
    let tx = match text {
        Named::Cells(_) | Named::Auto => {
            // Its style moves from the text to the title.
            if let Some(rich) = title.at(&["tx", "rich"]).cloned()
                && title.child("txPr").is_none()
            {
                let mut props = ns.element("<c:txPr></c:txPr>", links)?;
                props.children = rich
                    .children
                    .into_iter()
                    .map(|n| match n {
                        Node::Element(mut p) if p.name == "p" => {
                            p.children
                                .retain(|n| matches!(n, Node::Element(e) if e.name == "pPr"));
                            Node::Element(p)
                        }
                        n => n,
                    })
                    .collect();
                title.put(&TITLE_ORDER, props);
            }
            let Named::Cells(formula) = text else {
                title.remove("tx");
                return Ok(title);
            };
            let f = escape(formula);
            ns.element(
                &format!("<c:tx><c:strRef><c:f>{f}</c:f></c:strRef></c:tx>"),
                links,
            )?
        }
        Named::Text(text) => {
            let rich = title.at(&["tx", "rich"]).cloned();
            let from = rich.as_ref().or_else(|| title.child("txPr"));
            let body = from.and_then(|f| f.child("bodyPr")).cloned();
            let style = from.and_then(|f| f.child("p")).and_then(|p| p.child("pPr"));
            let run = rich
                .as_ref()
                .and_then(|r| r.elements("p").find_map(|p| p.at(&["r", "rPr"])))
                .cloned();
            let mut tx = ns.element(
                "<c:tx><c:rich><a:bodyPr/><a:lstStyle/></c:rich></c:tx>",
                links,
            )?;
            let mut paragraphs = Vec::new();
            for line in text.split('\n') {
                let mut p = ns.element(
                    &format!(
                        "<a:p><a:r><a:rPr lang=\"en-US\"/><a:t>{}</a:t></a:r></a:p>",
                        escape(line.trim_end_matches('\r'))
                    ),
                    links,
                )?;
                if let (Some(run), Some(r)) = (&run, p.child_mut("r")) {
                    r.put(&["rPr", "t"], run.clone());
                }
                if let Some(style) = style {
                    p.children.insert(0, Node::Element(style.clone()));
                }
                paragraphs.push(Node::Element(p));
            }
            if let Some(rich) = tx.child_mut("rich") {
                if let Some(body) = body {
                    rich.put(&["bodyPr", "lstStyle", "p"], body);
                }
                rich.children.extend(paragraphs);
            }
            tx
        }
    };
    title.put(&TITLE_ORDER, tx);
    Ok(title)
}

fn change_series(
    body: &mut Element,
    list: &[SeriesChange],
    chart: &Chart,
    ns: &Names,
    links: &mut Vec<Link>,
) -> Result<(), String> {
    let plot = body.child_mut("plotArea").ok_or("the chart has no plot")?;
    let next = chart.spec.series().map(|s| s.index + 1).max().unwrap_or(0);
    let mut next = next..;
    // Where new ones go: to the last series' kind.
    let groups: Vec<usize> = plot
        .children
        .iter()
        .enumerate()
        .filter(|(_, n)| matches!(n, Node::Element(e) if e.name.ends_with("Chart")))
        .map(|(i, _)| i)
        .collect();
    let last = chart.spec.series().max_by_key(|s| s.order).map(|s| s.index);
    let mut kept: Vec<(usize, u32, Element)> = Vec::new();
    let mut home = groups.first().copied().ok_or("the chart has no plot")?;
    for &g in &groups {
        let Node::Element(e) = &mut plot.children[g] else {
            continue;
        };
        for n in &e.children {
            let Node::Element(s) = n else { continue };
            if s.name != "ser" {
                continue;
            }
            let index = s.num("idx").and_then(as_u32).unwrap_or(0);
            if Some(index) == last {
                home = g;
            }
            kept.push((g, index, s.clone()));
        }
        e.remove("ser");
    }
    let mut by_group: std::collections::BTreeMap<usize, Vec<Element>> = Default::default();
    for (order, want) in list.iter().enumerate() {
        let found = want
            .index
            .and_then(|i| kept.iter().position(|k| k.1 == i))
            .map(|at| kept.swap_remove(at));
        let (g, mut e) = match found {
            Some((g, _, e)) => (g, e),
            None => {
                let index = next.next().unwrap_or(0);
                let Node::Element(of) = &plot.children[home] else {
                    return Err("the chart has no plot".to_owned());
                };
                let kind = group(of, &[], &chart.spec.theme.colors);
                let lined = kind.kind == Kind::Line && kind.markers;
                (
                    home,
                    ns.element(&series_xml(kind.kind, index, lined, None), links)?,
                )
            }
        };
        let scatter = matches!(&plot.children[g], Node::Element(p) if p.name == "scatterChart");
        let flag = ns.element(&format!("<c:order val=\"{order}\"/>"), links)?;
        e.put(&SERIES_ORDER, flag);
        // What it already says stays as it was written.
        let held = chart.spec.series().find(|s| Some(s.index) == want.index);
        let says = |s: &Source, f: &Option<String>| match (s, f) {
            (Source::Link(i), Some(f)) => chart.links.get(*i).is_some_and(|l| *l.formula == **f),
            (Source::None, None) => true,
            _ => false,
        };
        let same_name = held.is_some_and(|s| match (&s.name, &want.name) {
            (Source::Text(t), Some(Named::Text(w))) => **t == **w,
            (name, Some(Named::Cells(f))) => says(name, &Some(f.clone())),
            (Source::None, None | Some(Named::Auto)) => true,
            _ => false,
        });
        if !same_name {
            match &want.name {
                None | Some(Named::Auto) => e.remove("tx"),
                Some(Named::Text(t)) => {
                    let t = format!("<c:tx><c:v>{}</c:v></c:tx>", escape(t));
                    e.put(&SERIES_ORDER, ns.element(&t, links)?);
                }
                Some(Named::Cells(f)) => {
                    let f = escape(f);
                    let t = format!("<c:tx><c:strRef><c:f>{f}</c:f></c:strRef></c:tx>");
                    e.put(&SERIES_ORDER, ns.element(&t, links)?);
                }
            }
        }
        let (cat, val) = if scatter {
            ("xVal", "yVal")
        } else {
            ("cat", "val")
        };
        let mut give = |name: &str, f: &Option<String>| -> Result<(), String> {
            match f {
                None => e.remove(name),
                Some(f) => {
                    let f = escape(f);
                    let t = format!("<c:{name}><c:numRef><c:f>{f}</c:f></c:numRef></c:{name}>");
                    e.put(&SERIES_ORDER, ns.element(&t, links)?);
                }
            }
            Ok(())
        };
        if !want.keep_cats && !held.is_some_and(|s| says(&s.cats, &want.cats)) {
            give(cat, &want.cats)?;
        }
        if !want.keep_vals && !held.is_some_and(|s| says(&s.vals, &want.vals)) {
            give(val, &want.vals)?;
        }
        by_group.entry(g).or_default().push(e);
    }
    const BEFORE: [&str; 7] = [
        "barDir",
        "grouping",
        "varyColors",
        "scatterStyle",
        "wireframe",
        "radarStyle",
        "ofPieType",
    ];
    for (g, series) in by_group {
        let Node::Element(e) = &mut plot.children[g] else {
            continue;
        };
        let at = e
            .children
            .iter()
            .rposition(|n| matches!(n, Node::Element(c) if BEFORE.contains(&c.name.as_str())))
            .map_or(0, |i| i + 1);
        e.children
            .splice(at..at, series.into_iter().map(Node::Element));
    }
    Ok(())
}

// ----- New charts ----------------------------------------------------------

/// A series of a new chart: references without `=`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NewSeries {
    pub name: Option<String>,
    pub cats: Option<String>,
    pub vals: String,
}

/// What Excel writes for text in a chart: size (hundredths of a point).
fn text_props(size: u32, turn: &str, spacing: &str) -> String {
    format!(
        "<a:bodyPr rot=\"{turn}\" spcFirstLastPara=\"1\" vertOverflow=\"ellipsis\" vert=\"horz\" \
         wrap=\"square\" anchor=\"ctr\" anchorCtr=\"1\"/><a:lstStyle/><a:p><a:pPr><a:defRPr \
         sz=\"{size}\" b=\"0\" i=\"0\" u=\"none\" strike=\"noStrike\" kern=\"1200\"{spacing} \
         baseline=\"0\"><a:solidFill><a:schemeClr val=\"tx1\"><a:lumMod val=\"65000\"/><a:lumOff \
         val=\"35000\"/></a:schemeClr></a:solidFill><a:latin typeface=\"+mn-lt\"/><a:ea \
         typeface=\"+mn-ea\"/><a:cs typeface=\"+mn-cs\"/></a:defRPr></a:pPr><a:endParaRPr \
         lang=\"en-US\"/></a:p>"
    )
}

const NO_LOOK: &str = "<c:spPr><a:noFill/><a:ln><a:noFill/></a:ln><a:effectLst/></c:spPr>";

fn title_xml(upright: Option<bool>) -> String {
    let (size, spacing) = match upright {
        None => (1400, " spc=\"0\""),
        Some(_) => (1000, ""),
    };
    let turn = if upright == Some(true) {
        "-5400000"
    } else {
        "0"
    };
    format!(
        "<c:title><c:overlay val=\"0\"/>{NO_LOOK}<c:txPr>{}</c:txPr></c:title>",
        text_props(size, turn, spacing)
    )
}

fn legend_xml(side: &str) -> String {
    format!(
        "<c:legend><c:legendPos val=\"{side}\"/><c:overlay val=\"0\"/>{NO_LOOK}<c:txPr>{}</c:txPr>\
         </c:legend>",
        text_props(900, "0", "")
    )
}

/// The theme color of series (or slice) `index`, as Excel goes on when the
/// six accents are used up.
fn accent_xml(index: u32) -> String {
    let n = index % 6 + 1;
    let change = match index / 6 % 9 {
        0 => return format!("<a:schemeClr val=\"accent{n}\"/>"),
        1 => "<a:lumMod val=\"60000\"/>",
        2 => "<a:lumMod val=\"80000\"/><a:lumOff val=\"20000\"/>",
        3 => "<a:lumMod val=\"80000\"/>",
        4 => "<a:lumMod val=\"60000\"/><a:lumOff val=\"40000\"/>",
        5 => "<a:lumMod val=\"50000\"/>",
        6 => "<a:lumMod val=\"70000\"/><a:lumOff val=\"30000\"/>",
        7 => "<a:lumMod val=\"70000\"/>",
        _ => "<a:lumMod val=\"50000\"/><a:lumOff val=\"50000\"/>",
    };
    format!("<a:schemeClr val=\"accent{n}\">{change}</a:schemeClr>")
}

/// A series as Excel makes it: `markers` on a line; `slices` of a pie.
fn series_xml(kind: Kind, index: u32, markers: bool, slices: Option<u32>) -> String {
    let color = accent_xml(index);
    let fill = format!("<a:solidFill>{color}</a:solidFill>");
    let dots = format!(
        "<c:marker><c:symbol val=\"circle\"/><c:size val=\"5\"/><c:spPr>{fill}<a:ln w=\"9525\">\
         {fill}</a:ln><a:effectLst/></c:spPr></c:marker>"
    );
    let look = match kind {
        Kind::Column | Kind::Bar => format!(
            "<c:spPr>{fill}<a:ln><a:noFill/></a:ln><a:effectLst/></c:spPr><c:invertIfNegative \
             val=\"0\"/>"
        ),
        Kind::Line => format!(
            "<c:spPr><a:ln w=\"28575\" cap=\"rnd\">{fill}<a:round/></a:ln><a:effectLst/></c:spPr>\
             {}<c:smooth val=\"0\"/>",
            if markers {
                dots
            } else {
                "<c:marker><c:symbol val=\"none\"/></c:marker>".to_owned()
            }
        ),
        Kind::Scatter => format!(
            "<c:spPr><a:ln w=\"25400\" cap=\"rnd\"><a:noFill/><a:round/></a:ln><a:effectLst/>\
             </c:spPr>{dots}<c:smooth val=\"0\"/>"
        ),
        Kind::Pie => (0..slices.unwrap_or(0))
            .map(|i| {
                format!(
                    "<c:dPt><c:idx val=\"{i}\"/><c:bubble3D val=\"0\"/><c:spPr><a:solidFill>{}\
                     </a:solidFill><a:ln w=\"19050\"><a:solidFill><a:schemeClr val=\"lt1\"/>\
                     </a:solidFill></a:ln><a:effectLst/></c:spPr></c:dPt>",
                    accent_xml(i)
                )
            })
            .collect(),
    };
    format!("<c:ser><c:idx val=\"{index}\"/><c:order val=\"{index}\"/>{look}</c:ser>")
}

fn line_xml(light: bool) -> String {
    let (m, o) = if light { (15, 85) } else { (25, 75) };
    format!(
        "<a:ln w=\"9525\" cap=\"flat\" cmpd=\"sng\" algn=\"ctr\"><a:solidFill><a:schemeClr \
         val=\"tx1\"><a:lumMod val=\"{m}000\"/><a:lumOff val=\"{o}000\"/></a:schemeClr>\
         </a:solidFill><a:round/></a:ln><a:effectLst/>"
    )
}

/// What a new chart is made of.
#[derive(Debug, Clone, PartialEq)]
pub struct NewChart {
    pub kind: Kind,
    pub series: Vec<NewSeries>,
    /// How many slices a pie has.
    pub slices: u32,
    /// The categories are dates.
    pub dates: bool,
    pub title: bool,
    pub legend: bool,
}

/// A chart as Excel inserts it.
pub fn new_chart(new: &NewChart, theme: &ChartTheme) -> Result<Chart, String> {
    let kind = new.kind;
    let mut series = String::new();
    for (i, s) in (0..).zip(&new.series) {
        let one = series_xml(kind, i, false, Some(new.slices.min(1000)));
        let head = format!("<c:order val=\"{i}\"/>");
        let name = s.name.as_ref().map_or(String::new(), |f| {
            format!("<c:tx><c:strRef><c:f>{}</c:f></c:strRef></c:tx>", escape(f))
        });
        let one = one.replacen(&head, &format!("{head}{name}"), 1);
        let (cat, val) = if kind == Kind::Scatter {
            ("xVal", "yVal")
        } else {
            ("cat", "val")
        };
        let cats = s.cats.as_ref().map_or(String::new(), |f| {
            let f = escape(f);
            format!("<c:{cat}><c:numRef><c:f>{f}</c:f></c:numRef></c:{cat}>")
        });
        let vals = format!(
            "<c:{val}><c:numRef><c:f>{}</c:f></c:numRef></c:{val}>",
            escape(&s.vals)
        );
        // Before `<c:smooth>`, which ends a line's series.
        let end = one
            .rfind("<c:smooth")
            .or_else(|| one.rfind("</c:ser>"))
            .unwrap_or(one.len());
        let _ = write!(series, "{}{cats}{vals}{}", &one[..end], &one[end..]);
    }
    let none = "<c:dLbls><c:showLegendKey val=\"0\"/><c:showVal val=\"0\"/><c:showCatName \
                val=\"0\"/><c:showSerName val=\"0\"/><c:showPercent val=\"0\"/><c:showBubbleSize \
                val=\"0\"/>";
    let plain = format!("{none}</c:dLbls>");
    let (x, y) = (500_000_001u32, 500_000_002u32);
    let ids = format!("<c:axId val=\"{x}\"/><c:axId val=\"{y}\"/>");
    let group = match kind {
        Kind::Column | Kind::Bar => {
            let (dir, gap, overlap) = if kind == Kind::Column {
                ("col", 219, -27)
            } else {
                ("bar", 182, 0)
            };
            let overlap = if overlap == 0 {
                String::new()
            } else {
                format!("<c:overlap val=\"{overlap}\"/>")
            };
            format!(
                "<c:barChart><c:barDir val=\"{dir}\"/><c:grouping val=\"clustered\"/><c:varyColors \
                 val=\"0\"/>{series}{plain}<c:gapWidth val=\"{gap}\"/>{overlap}{ids}</c:barChart>"
            )
        }
        Kind::Line => format!(
            "<c:lineChart><c:grouping val=\"standard\"/><c:varyColors val=\"0\"/>{series}{plain}\
             <c:smooth val=\"0\"/>{ids}</c:lineChart>"
        ),
        Kind::Pie => format!(
            "<c:pieChart><c:varyColors val=\"1\"/>{series}{none}<c:showLeaderLines val=\"1\"/>\
             </c:dLbls><c:firstSliceAng val=\"0\"/></c:pieChart>"
        ),
        Kind::Scatter => format!(
            "<c:scatterChart><c:scatterStyle val=\"lineMarker\"/><c:varyColors val=\"0\"/>{series}\
             {plain}{ids}</c:scatterChart>"
        ),
    };
    let labels = format!("<c:txPr>{}</c:txPr>", text_props(900, "-60000000", ""));
    let grid = format!(
        "<c:majorGridlines><c:spPr>{}</c:spPr></c:majorGridlines>",
        line_xml(true)
    );
    let marks = "<c:numFmt formatCode=\"General\" sourceLinked=\"1\"/><c:majorTickMark \
                 val=\"none\"/><c:minorTickMark val=\"none\"/><c:tickLblPos val=\"nextTo\"/>";
    let start = |id: u32, pos: &str| {
        format!(
            "<c:axId val=\"{id}\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete \
             val=\"0\"/><c:axPos val=\"{pos}\"/>"
        )
    };
    let lined = |light: bool| format!("<c:spPr><a:noFill/>{}</c:spPr>", line_xml(light));
    let cross = |id: u32| format!("<c:crossAx val=\"{id}\"/><c:crosses val=\"autoZero\"/>");
    let (first, second) = if kind == Kind::Bar {
        ("l", "b")
    } else {
        ("b", "l")
    };
    let axes = match kind {
        Kind::Pie => String::new(),
        Kind::Scatter => [(x, y, "b"), (y, x, "l")]
            .iter()
            .map(|(id, other, pos)| {
                format!(
                    "<c:valAx>{}{grid}{marks}{}{labels}{}<c:crossBetween val=\"midCat\"/></c:valAx>",
                    start(*id, pos),
                    lined(false),
                    cross(*other)
                )
            })
            .collect(),
        _ => {
            let cats = format!("{}{marks}{}{labels}{}", start(x, first), lined(true), cross(y));
            let cats = if new.dates {
                format!(
                    "<c:dateAx>{cats}<c:auto val=\"1\"/><c:lblOffset val=\"100\"/></c:dateAx>"
                )
            } else {
                format!(
                    "<c:catAx>{cats}<c:auto val=\"1\"/><c:lblAlgn val=\"ctr\"/><c:lblOffset \
                     val=\"100\"/><c:noMultiLvlLbl val=\"0\"/></c:catAx>"
                )
            };
            format!(
                "{cats}<c:valAx>{}{grid}{marks}{NO_LOOK}{labels}{}<c:crossBetween \
                 val=\"between\"/></c:valAx>",
                start(y, second),
                cross(x)
            )
        }
    };
    let title = if new.title {
        title_xml(None)
    } else {
        String::new()
    };
    let legend = if new.legend {
        legend_xml("b")
    } else {
        String::new()
    };
    let text = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<c:chartSpace \
         xmlns:c=\"{CHART_NS}\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" \
         xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><c:date1904 \
         val=\"0\"/><c:roundedCorners val=\"0\"/><mc:AlternateContent \
         xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\"><mc:Choice \
         Requires=\"c14\" xmlns:c14=\"http://schemas.microsoft.com/office/drawing/2007/8/2/chart\">\
         <c14:style val=\"102\"/></mc:Choice><mc:Fallback><c:style val=\"2\"/></mc:Fallback>\
         </mc:AlternateContent><c:chart>{title}<c:autoTitleDeleted val=\"{}\"/><c:plotArea>\
         <c:layout/>{group}{axes}{NO_LOOK}</c:plotArea>{legend}<c:plotVisOnly val=\"1\"/>\
         <c:dispBlanksAs val=\"gap\"/><c:extLst><c:ext \
         uri=\"{{56B9EC1D-385E-4148-901F-78D8002777C0}}\" \
         xmlns:c16r3=\"http://schemas.microsoft.com/office/drawing/2017/03/chart\">\
         <c16r3:dataDisplayOptions16><c16r3:dispNaAsBlank val=\"1\"/></c16r3:dataDisplayOptions16>\
         </c:ext></c:extLst></c:chart><c:spPr><a:solidFill><a:schemeClr val=\"bg1\"/></a:solidFill>\
         {}</c:spPr><c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr/></a:pPr><a:endParaRPr \
         lang=\"en-US\"/></a:p></c:txPr></c:chartSpace>",
        u8::from(!new.title),
        line_xml(true)
    );
    read(&text, None, theme)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok<T>(r: Result<T, String>) -> T {
        r.unwrap_or_else(|err| panic!("{err}"))
    }

    fn points(numbers: &[f64]) -> Arc<Points> {
        Arc::new(Points {
            numbers: numbers.to_vec(),
            ..empty_points()
        })
    }

    fn texts(list: &[&str]) -> Arc<Points> {
        Arc::new(Points {
            numbers: vec![0.0; list.len()],
            texts: (0..).zip(list.iter().map(|t| Arc::from(*t))).collect(),
            ..empty_points()
        })
    }

    /// Two series over three categories, with what a reader finds saved.
    fn sample(kind: Kind) -> (Chart, Vec<Arc<Points>>) {
        let one = |c: &str| NewSeries {
            name: Some(format!("Data!${c}$1")),
            cats: Some("Data!$A$2:$A$4".into()),
            vals: format!("Data!${c}$2:${c}$4"),
        };
        let new = NewChart {
            kind,
            series: vec![one("B"), one("C")],
            slices: 3,
            dates: false,
            title: true,
            legend: true,
        };
        let chart = ok(new_chart(&new, &ChartTheme::default()));
        let cats = texts(&["a", "b & c", "d"]);
        let values = vec![
            texts(&["North"]),
            cats.clone(),
            points(&[1.0, f64::NAN, 2.5]),
            texts(&["South"]),
            cats,
            points(&[3.0, 4.0, 5.0]),
        ];
        (chart, values)
    }

    const KINDS: [Kind; 5] = [
        Kind::Column,
        Kind::Bar,
        Kind::Line,
        Kind::Pie,
        Kind::Scatter,
    ];

    /// Points as Excel writes them are taken without the XML reader: they
    /// give what it gives, whatever lies between and after them.
    #[test]
    fn points_read_the_same_quickly_and_slowly() {
        let pt = |i: usize, t: &str| format!("<c:pt idx=\"{i}\"><c:v>{t}</c:v></c:pt>");
        let odd = [
            pt(0, "1.5"),
            pt(1, "a &amp; b"),
            pt(3, "#N/A"),
            "\n  ".to_owned(),
            pt(4, "\u{00e9}t\u{00e9} \u{1f600}"),
            "<c:pt idx=\"5\" formatCode=\"0%\"><c:v>7</c:v></c:pt>".to_owned(),
            pt(6, ""),
            pt(7, "-2E-3"),
            pt(99_999_999, "8"),
            "<c:pt idx=\"8\"><c:v>9</c:v><c:extLst/></c:pt>".to_owned(),
            pt(9, "10"),
        ]
        .concat();
        let file = |points: &str| {
            let cache = |kind: &str| {
                format!(
                    "<c:{kind}Ref><c:f>S!$A$1:$A$12</c:f><c:{kind}Cache><c:ptCount val=\"12\"/>\
                     {points}</c:{kind}Cache></c:{kind}Ref>"
                )
            };
            let levels = format!(
                "<c:multiLvlStrRef><c:f>S!$A$1:$B$12</c:f><c:multiLvlStrCache>\
                 <c:ptCount val=\"12\"/><c:lvl>{points}</c:lvl><c:lvl>{points}</c:lvl>\
                 </c:multiLvlStrCache></c:multiLvlStrRef>"
            );
            format!(
                "<c:chartSpace><c:ser><c:tx>{}</c:tx><c:cat>{levels}</c:cat><c:val>{}</c:val>\
                 <c:smooth val=\"0\"/></c:ser><c:end a=\"1\">text</c:end></c:chartSpace>\n",
                cache("str"),
                cache("num")
            )
        };
        let quick = ok(tree(&file(&odd)));
        // Other quotes are XML just as good, and not Excel's.
        let slow = ok(tree(&file(&odd.replace("idx=\"", "idx =\""))));
        assert_eq!(quick.0, slow.0);
        assert_eq!(quick.1.len(), 3);
        for (q, s) in quick.1.iter().zip(&slow.1) {
            let (q, s) = (q.saved.as_deref(), s.saved.as_deref());
            let (Some(q), Some(s)) = (q, s) else {
                panic!("nothing saved");
            };
            assert!(same_points(q, s), "{q:?}\n{s:?}");
            assert_eq!(q.len(), 12);
            assert_eq!(q.numbers[0], 1.5);
            assert_eq!(q.numbers[9], 10.0);
            assert_eq!(q.text(1).map(|t| &**t), Some("a & b"));
        }
        let taken = skim_points(odd.as_bytes(), "c:", |_, _| {});
        assert_eq!(taken, pt(0, "1.5").len(), "the next one is XML's to read");
        let plain = pt(0, "1") + &pt(1, "2");
        assert_eq!(skim_points(plain.as_bytes(), "c:", |_, _| {}), plain.len());
    }

    #[test]
    fn every_kind_reads_back_as_written() {
        for kind in KINDS {
            let (chart, values) = sample(kind);
            let text = write(&chart, &values);
            let again = ok(read(&text, None, &ChartTheme::default()));
            assert_eq!(again.spec.groups[0].kind, kind);
            assert_eq!(*again.spec, *chart.spec, "{kind:?}");
            let saved: Vec<_> = again.links.iter().map(|l| l.saved.clone()).collect();
            assert_eq!(saved[0], Some(values[0].clone()));
            assert_eq!(saved[1], Some(values[1].clone()), "& is written and read");
            let held = saved[2].as_ref().unwrap_or_else(|| panic!("no values"));
            assert!(held.numbers[1].is_nan() && held.numbers[2] == 2.5);
            // Byte for byte from then on.
            assert_eq!(write(&again, &values), text, "{kind:?}");
        }
    }

    #[test]
    fn titles_come_and_go() {
        let (chart, values) = sample(Kind::Column);
        let named = ok(edit(
            &chart,
            &Edit::Title(Some(Named::Text("A < B".into()))),
        ));
        let title = |c: &Chart| c.spec.title.clone().map(|t| t.text);
        assert_eq!(title(&named), Some(Source::Text("A < B".into())));
        let look = |c: &Chart| c.spec.title.as_ref().map(|t| t.style.clone());
        assert_eq!(look(&named), look(&chart), "it looks the same");
        let again = ok(edit(
            &named,
            &Edit::Title(Some(Named::Text("Two\nlines".into()))),
        ));
        assert_eq!(title(&again), Some(Source::Text("Two\nlines".into())));
        assert_eq!(write(&again, &values).matches("<a:t>").count(), 2);
        let none = ok(edit(&again, &Edit::Title(None)));
        assert_eq!(title(&none), None);
        assert!(write(&none, &values).contains("<c:autoTitleDeleted val=\"1\"/>"));
        let linked = ok(edit(
            &again,
            &Edit::Title(Some(Named::Cells("Data!$A$1".into()))),
        ));
        let Some(Source::Link(i)) = title(&linked) else {
            panic!("not linked")
        };
        assert_eq!(&*linked.links[i].formula, "Data!$A$1");
        assert_eq!(linked.links.len(), chart.links.len() + 1);
        assert_eq!(look(&linked), look(&chart));
    }

    #[test]
    fn axis_titles_and_the_legend() {
        let (chart, _) = sample(Kind::Bar);
        let upright = chart.spec.axes[0].id;
        let named = Some(Named::Text("Months".into()));
        let new = ok(edit(&chart, &Edit::AxisTitle(upright, named)));
        let title = new.spec.axes[0].title.clone().unwrap_or_default();
        assert_eq!(title.text, Source::Text("Months".into()));
        assert_eq!(title.style.turn, Some(-90.0));
        assert!(new.spec.axes[1].title.is_none());
        let back = ok(edit(&new, &Edit::AxisTitle(upright, None)));
        assert_eq!(*back.spec, *chart.spec);
        assert!(edit(&chart, &Edit::AxisTitle(7, None)).is_err());
        let side = |c: &Chart| c.spec.legend.as_ref().map(|l| l.side);
        let left = ok(edit(&chart, &Edit::Legend(Some(Side::Left))));
        assert_eq!(side(&left), Some(Side::Left));
        let none = ok(edit(&left, &Edit::Legend(None)));
        assert_eq!(side(&none), None);
        let top = ok(edit(&none, &Edit::Legend(Some(Side::Top))));
        assert_eq!(side(&top), Some(Side::Top));
    }

    fn as_it_is(chart: &Chart) -> Vec<SeriesChange> {
        let f = |s: &Source| match s {
            Source::Link(i) => Some(chart.links[*i].formula.to_string()),
            _ => None,
        };
        chart
            .spec
            .series()
            .map(|s| SeriesChange {
                index: Some(s.index),
                name: f(&s.name).map(Named::Cells),
                cats: f(&s.cats),
                vals: f(&s.vals),
                keep_cats: false,
                keep_vals: false,
            })
            .collect()
    }

    #[test]
    fn series_change_places_names_and_cells() {
        for kind in KINDS {
            let (chart, values) = sample(kind);
            let list = as_it_is(&chart);
            let same = ok(edit(&chart, &Edit::Series(list.clone())));
            assert_eq!(write(&same, &values), write(&chart, &values), "{kind:?}");

            let mut list = list;
            list.reverse();
            list[0].name = Some(Named::Text("Typed".into()));
            list[1].vals = Some("Other!$B$2:$B$9".into());
            list.push(SeriesChange {
                index: None,
                name: None,
                cats: None,
                vals: Some("Data!$D$2:$D$4".into()),
                keep_cats: false,
                keep_vals: false,
            });
            let new = ok(edit(&chart, &Edit::Series(list)));
            let series: Vec<&Series> = new.spec.series().collect();
            let order: Vec<u32> = series.iter().map(|s| s.index).collect();
            assert_eq!(order, [1, 0, 2], "{kind:?}");
            assert_eq!(series[0].name, Source::Text("Typed".into()));
            let vals = |i: usize| match series[i].vals {
                Source::Link(l) => new.links[l].formula.to_string(),
                _ => panic!("no values"),
            };
            assert_eq!(vals(1), "Other!$B$2:$B$9");
            assert_eq!(vals(2), "Data!$D$2:$D$4");
            // The schema's order inside each series.
            let text = write(&new, &[]);
            for one in text.split("<c:ser>").skip(1) {
                let at = |t: &str| one.find(t);
                assert!(at("<c:order") < at("<c:spPr").or(at("<c:dPt")).or(Some(usize::MAX)));
                let val = at("<c:val>").or_else(|| at("<c:yVal>"));
                assert!(val.is_some() && at("<c:smooth").is_none_or(|s| Some(s) > val));
            }
            let gone = ok(edit(&new, &Edit::Series(Vec::new())));
            assert_eq!(gone.spec.series().count(), 0);
        }
    }

    #[test]
    fn what_we_do_not_know_stays() {
        let (chart, values) = sample(Kind::Line);
        let text = write(&chart, &values);
        // Something of a later Excel inside a reference, another prefix for
        // the chart, comments and spaces.
        let text = text
            .replacen(
                "</c:strCache></c:strRef></c:cat>",
                "</c:strCache><c:extLst><c:ext uri=\"{x}\" xmlns:c15=\"y\"><c15:fullRef><c15:sqref>\
                 Data!$A$2:$A$9</c15:sqref></c15:fullRef></c:ext></c:extLst></c:strRef></c:cat>",
                1,
            )
            .replacen("<c:plotVisOnly", "<!-- here --> <c:plotVisOnly", 1)
            .replace("<c:", "<k:")
            .replace("</c:", "</k:")
            .replace("xmlns:c=", "xmlns:k=");
        let chart = ok(read(&text, None, &ChartTheme::default()));
        let mut all = values.clone();
        all.insert(1, points(&[]));
        assert!(write(&chart, &all) == text, "as it was written");
        assert_eq!(&*chart.links[1].formula, "Data!$A$2:$A$9");
        assert_eq!(chart.links[2].open.as_deref(), Some("strRef"));
        let named = ok(edit(&chart, &Edit::Title(Some(Named::Text("x".into())))));
        let text = write(&named, &values);
        assert!(text.contains("<k:tx><k:rich>") && !text.contains("<c:"));
    }

    #[test]
    fn colors_as_the_theme_has_them() {
        let t = Colors::default();
        let of = |xml: &str| {
            let e = ok(snippet(&format!("<x>{xml}</x>"), &mut Vec::new()));
            color(&e, &t)
        };
        let gray = of(
            "<a:schemeClr val=\"tx1\"><a:lumMod val=\"65000\"/><a:lumOff val=\"35000\"/></a:schemeClr>",
        );
        assert_eq!(gray, Some(Ink::neutral(0x595959)));
        assert_eq!(of("<a:srgbClr val=\"FF8000\"/>"), Some(Ink::rgb(0xFF8000)));
        assert_eq!(
            of("<a:schemeClr val=\"accent2\"/>"),
            Some(Ink::rgb(0xED7D31))
        );
        let half = of("<a:srgbClr val=\"000000\"><a:alpha val=\"50000\"/></a:srgbClr>");
        assert_eq!(half.map(|i| i.alpha), Some(0.5));
    }

    #[test]
    fn kinds_we_do_not_draw_say_what_they_are() {
        let (chart, values) = sample(Kind::Line);
        let text = write(&chart, &values)
            .replace("lineChart", "radarChart")
            .replace(
                "<c:grouping val=\"standard\"/>",
                "<c:radarStyle val=\"marker\"/>",
            );
        let chart = ok(read(&text, None, &ChartTheme::default()));
        assert_eq!(chart.spec.unknown, Some("Radar chart"));
        assert_eq!(write(&chart, &values), text);
        assert!(read("<a/>", None, &ChartTheme::default()).is_err());
        assert!(read("<c:chartSpace><c:chart>", None, &ChartTheme::default()).is_err());
    }
}
