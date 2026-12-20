//! The drawing parts of a file (`xl/drawings/drawingN.xml`): what lies over
//! a sheet's cells, read for the engine ([`fs_calc::drawing`]) and written
//! back.
//!
//! An object that hasn't changed is written byte for byte as the file had
//! it. One that moved keeps everything but its anchor, so what we don't
//! know of it (effects, text, charts) survives. Pictures inserted since are
//! written as Excel writes them.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use fs_calc::Axis;
use fs_calc::chart::Chart;
use fs_calc::drawing::{
    Anchor, CellPoint, Drawn, EMU_PER_PX, Frame, Grid, Media, Origin, Piece, Placement, Sizes,
    Turn, next_id, point_at,
};
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::chart::{CHART_NS, CHART_REL};
use crate::keep::encode_target;
use crate::shift::set_attrs;
use crate::xml::{self, REL_NS, Rel};

const XDR_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const SVG_NS: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";
const SVG_EXT: &str = "{96DAC541-7B7A-43D3-8B79-37D633B846F1}";
pub(crate) const IMAGE_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image";

/// Sixtieths of a thousandth of a degree, the file's unit for turns.
const PER_DEGREE: f64 = 60_000.0;

fn is_anchor(local: &str) -> bool {
    matches!(local, "twoCellAnchor" | "oneCellAnchor" | "absoluteAnchor")
}

/// An object's anchor as the file has it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum RawAnchor {
    /// A `twoCellAnchor`, whose `editAs` says how it moves.
    Two(CellPoint, CellPoint, Placement),
    One(CellPoint, i64, i64),
    Absolute(Frame),
}

impl RawAnchor {
    /// As the engine holds it, on a sheet with these sizes.
    fn resolve(&self, grid: &dyn Grid) -> Anchor {
        match *self {
            RawAnchor::Two(from, to, placement) => {
                let two = Anchor::TwoCell { from, to };
                let frame = || two.frame(grid);
                match placement {
                    Placement::MoveAndSize => two,
                    Placement::Move => Anchor::OneCell {
                        from,
                        w: frame().w,
                        h: frame().h,
                    },
                    Placement::Free => Anchor::Absolute(frame()),
                }
            }
            RawAnchor::One(from, w, h) => Anchor::OneCell { from, w, h },
            RawAnchor::Absolute(frame) => Anchor::Absolute(frame),
        }
    }

    /// Its size comes from cells, though it doesn't follow them: it must be
    /// written again when they change size.
    fn needs_sizes(&self) -> bool {
        matches!(self, RawAnchor::Two(_, _, p) if *p != Placement::MoveAndSize)
    }

    /// Whether it still says where `anchor` is, to the pixel.
    fn says(&self, anchor: &Anchor, grid: &dyn Grid) -> bool {
        let near = |a: i64, b: i64| (a - b).abs() <= EMU_PER_PX;
        match (self.resolve(grid), *anchor) {
            (
                Anchor::OneCell { from, w, h },
                Anchor::OneCell {
                    from: from2,
                    w: w2,
                    h: h2,
                },
            ) => from == from2 && near(w, w2) && near(h, h2),
            (Anchor::Absolute(a), Anchor::Absolute(b)) => {
                near(a.x, b.x) && near(a.y, b.y) && near(a.w, b.w) && near(a.h, b.h)
            }
            (a, b) => a == b,
        }
    }
}

/// An object of a drawing part.
#[derive(Debug, Clone)]
pub(crate) struct Raw {
    /// Where it is in the part's text.
    span: (usize, usize),
    anchor: RawAnchor,
    name: String,
    turn: Turn,
    pieces: Vec<Piece>,
    /// It points at nothing but images, links and a chart we hold.
    copies: bool,
    pub(crate) chart: Option<RawChart>,
}

/// The chart an object shows.
#[derive(Debug, Clone)]
pub(crate) struct RawChart {
    /// The id of its relationship in the drawing, and its part.
    rel: String,
    pub(crate) path: String,
    /// One of the newer kinds (waterfall, treemap...), in a format of its
    /// own.
    pub(crate) newer: bool,
    /// What the part says, once read.
    pub(crate) text: Option<String>,
}

/// A position along a group: child units to shares of the object.
#[derive(Debug, Clone, Copy)]
struct Scale {
    x: (f64, f64),
    y: (f64, f64),
}

/// An `<a:xfrm>`: left, top, width, height, and the children's of a group.
#[derive(Debug, Clone, Copy, Default)]
struct Xfrm {
    own: [f64; 4],
    inner: [f64; 4],
    turn: Turn,
}

impl Xfrm {
    /// The shares of the object a group's children are placed by; `outer`:
    /// the group's own, inside another.
    fn scale(&self, outer: Option<Scale>) -> Scale {
        let [_, _, w, h] = self.inner;
        let along = |start: f64, size: f64, (at, share): (f64, f64)| {
            let k = if size > 0.0 { share / size } else { 0.0 };
            (at - start * k, k)
        };
        let (x, y) = match outer {
            None => ((0.0, 1.0), (0.0, 1.0)),
            Some(o) => {
                let [l, t, w, h] = self.own;
                (
                    (o.x.0 + l * o.x.1, w * o.x.1),
                    (o.y.0 + t * o.y.1, h * o.y.1),
                )
            }
        };
        Scale {
            x: along(self.inner[0], w, x),
            y: along(self.inner[1], h, y),
        }
    }
}

#[derive(Default)]
struct Pic {
    image: Option<String>,
    svg: Option<String>,
    crop: [f64; 4],
    xfrm: Xfrm,
}

/// The objects of drawing part `path`, in order.
pub(crate) fn parse(text: &str, path: &str, rels: &[Rel]) -> Result<Vec<Raw>, String> {
    let top = xml::top(text)?;
    let mut raws = Vec::with_capacity(top.children.len());
    let dir = xml::folder(path);
    let by_id: HashMap<&str, &Rel> = rels.iter().map(|r| (r.id.as_str(), r)).collect();
    for child in &top.children {
        let object = text
            .get(child.start..child.end)
            .ok_or("bad XML positions")?;
        match parse_object(object, dir, &by_id)? {
            Some(raw) => raws.push(Raw {
                span: (child.start, child.end),
                ..raw
            }),
            None => return Err(format!("{path} holds a {} without an anchor", child.name)),
        }
    }
    Ok(raws)
}

fn parse_object(text: &str, dir: &str, rels: &HashMap<&str, &Rel>) -> Result<Option<Raw>, String> {
    let mut reader = Reader::from_str(text);
    let mut names: Vec<String> = Vec::new();
    let mut kind: Option<(String, Placement)> = None;
    // Column, its offset, row, its offset: of `from` and of `to`.
    let mut ends = [[0i64; 4]; 2];
    let mut frame = Frame::default();
    let mut name: Option<String> = None;
    let mut hidden = false;
    let mut turn = Turn::default();
    let mut pieces = Vec::new();
    let mut copies = true;
    let mut chart: Option<RawChart> = None;
    let mut pic: Option<Pic> = None;
    let mut groups: Vec<(Xfrm, Option<Scale>)> = Vec::new();
    // What older programs show instead.
    let mut fallback = 0usize;
    let part = |id: &Option<String>| -> Option<Media> {
        let rel = rels.get(id.as_deref()?).filter(|r| !r.external)?;
        Some(Media::Part(xml::resolve(dir, &rel.target)?.into()))
    };
    loop {
        let event = reader
            .read_event()
            .map_err(|e| format!("bad drawing: {e}"))?;
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::Start(tag) | Event::Empty(tag) => {
                let local = xml::local(tag.name().0).to_owned();
                let a = xml::attrs(&tag);
                for (key, value) in &a {
                    if key.contains(':')
                        && !key.starts_with("xmlns")
                        && let Some(rel) = rels.get(value.as_str())
                    {
                        let newer = rel.kind() == "chartEx";
                        // One in a group stays as it is.
                        let path = (newer || rel.kind() == "chart")
                            .then(|| xml::resolve(dir, &rel.target))
                            .flatten()
                            .filter(|_| {
                                local == "chart"
                                    && fallback == 0
                                    && chart.is_none()
                                    && !rel.external
                                    && !names.iter().any(|n| n == "grpSp")
                            });
                        if let Some(path) = path {
                            copies &= !newer;
                            chart = Some(RawChart {
                                rel: value.clone(),
                                path,
                                newer,
                                text: None,
                            });
                        } else {
                            copies &= matches!(rel.kind(), "image" | "hyperlink" | "hdphoto");
                        }
                    }
                }
                let int = |k: &str| -> i64 {
                    xml::attr(&a, k)
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0)
                };
                let num = |k: &str| int(k) as f64;
                let parent = names.last().map_or("", String::as_str);
                let of_anchor = is_anchor(parent);
                if fallback > 0 {
                    if !empty {
                        fallback += 1;
                    }
                } else {
                    match local.as_str() {
                        "Fallback" if !empty => fallback = 1,
                        l if is_anchor(l) && kind.is_none() => {
                            let placement = match xml::attr(&a, "editAs") {
                                Some("oneCell") => Placement::Move,
                                Some("absolute") => Placement::Free,
                                _ => Placement::MoveAndSize,
                            };
                            kind = Some((local.clone(), placement));
                        }
                        "ext" if of_anchor => (frame.w, frame.h) = (int("cx"), int("cy")),
                        "pos" if of_anchor => (frame.x, frame.y) = (int("x"), int("y")),
                        "cNvPr" if name.is_none() => {
                            name = Some(xml::attr(&a, "name").unwrap_or_default().to_owned());
                            hidden = matches!(xml::attr(&a, "hidden"), Some("1" | "true"));
                        }
                        "grpSp" if !empty => groups.push((Xfrm::default(), None)),
                        "pic" if !empty => pic = Some(Pic::default()),
                        "xfrm" if parent == "spPr" || parent == "grpSpPr" => {
                            let flip = |k| matches!(xml::attr(&a, k), Some("1" | "true"));
                            let turned = Turn {
                                degrees: num("rot") / PER_DEGREE,
                                flip_h: flip("flipH"),
                                flip_v: flip("flipV"),
                            };
                            match (&mut pic, groups.last_mut()) {
                                (Some(p), _) => p.xfrm.turn = turned,
                                (None, Some((g, _))) if parent == "grpSpPr" => g.turn = turned,
                                _ => {}
                            }
                        }
                        "off" | "ext" | "chOff" | "chExt" if parent == "xfrm" => {
                            let x = match (&mut pic, groups.last_mut()) {
                                (Some(p), _) => Some(&mut p.xfrm),
                                (None, Some((g, _)))
                                    if names
                                        .iter()
                                        .rev()
                                        .nth(1)
                                        .is_some_and(|n| n == "grpSpPr") =>
                                {
                                    Some(g)
                                }
                                _ => None,
                            };
                            if let Some(x) = x {
                                match local.as_str() {
                                    "off" => (x.own[0], x.own[1]) = (num("x"), num("y")),
                                    "ext" => (x.own[2], x.own[3]) = (num("cx"), num("cy")),
                                    "chOff" => (x.inner[0], x.inner[1]) = (num("x"), num("y")),
                                    _ => (x.inner[2], x.inner[3]) = (num("cx"), num("cy")),
                                }
                            }
                        }
                        "blip" | "svgBlip" => {
                            if let Some(p) = &mut pic {
                                let id = a
                                    .iter()
                                    .find(|(k, _)| k.ends_with(":embed"))
                                    .map(|(_, v)| v.clone());
                                if local == "blip" {
                                    p.image = id;
                                } else {
                                    p.svg = id;
                                }
                            }
                        }
                        "srcRect" => {
                            if let Some(p) = &mut pic {
                                p.crop = ["l", "t", "r", "b"].map(|k| share(xml::attr(&a, k)));
                            }
                        }
                        _ => {}
                    }
                }
                if !empty {
                    names.push(local);
                }
            }
            Event::End(_) => {
                let local = names.pop().unwrap_or_default();
                if fallback > 0 {
                    fallback -= 1;
                    continue;
                }
                match local.as_str() {
                    "grpSpPr" => {
                        let outer = groups.iter().rev().nth(1).and_then(|g| g.1);
                        if let Some((x, scale)) = groups.last_mut() {
                            *scale = Some(x.scale(outer));
                        }
                    }
                    "grpSp" => {
                        if let Some((x, _)) = groups.pop()
                            && groups.is_empty()
                        {
                            turn = x.turn;
                        }
                    }
                    "pic" => {
                        let Some(p) = pic.take() else {
                            continue;
                        };
                        let scale = groups.last().and_then(|g| g.1);
                        let svg = part(&p.svg);
                        let Some(image) = part(&p.image).or_else(|| svg.clone()) else {
                            continue;
                        };
                        let mut piece = Piece::whole(image, svg);
                        piece.crop = p.crop;
                        match scale {
                            Some(s) => {
                                let [l, t, w, h] = p.xfrm.own;
                                piece.frame =
                                    [s.x.0 + l * s.x.1, s.y.0 + t * s.y.1, w * s.x.1, h * s.y.1];
                                piece.turn = p.xfrm.turn;
                            }
                            None => turn = p.xfrm.turn,
                        }
                        pieces.push(piece);
                    }
                    _ => {}
                }
            }
            Event::Text(t) if fallback == 0 => {
                let n = names.len();
                if n < 3 || !is_anchor(&names[n - 3]) {
                    continue;
                }
                let end = match names[n - 2].as_str() {
                    "from" => 0,
                    "to" => 1,
                    _ => continue,
                };
                let at = ["col", "colOff", "row", "rowOff"]
                    .iter()
                    .position(|k| *k == names[n - 1]);
                if let (Some(at), Ok(v)) = (at, t.as_ref().trim().parse::<i64>()) {
                    ends[end][at] = v;
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let Some((kind, placement)) = kind else {
        return Ok(None);
    };
    let line =
        |v: i64, max: u32| u32::try_from(v.saturating_add(1).clamp(1, i64::from(max))).unwrap_or(1);
    let [from, to] = ends.map(|[col, dx, row, dy]| CellPoint {
        row: line(row, fs_calc::MAX_ROWS),
        col: line(col, fs_calc::MAX_COLS),
        dx: dx.max(0),
        dy: dy.max(0),
    });
    let anchor = match kind.as_str() {
        "twoCellAnchor" => RawAnchor::Two(from, to, placement),
        "oneCellAnchor" => RawAnchor::One(from, frame.w, frame.h),
        _ => RawAnchor::Absolute(frame),
    };
    if hidden {
        pieces.clear();
        copies &= chart.is_none();
        chart = None;
    }
    Ok(Some(Raw {
        span: (0, 0),
        anchor,
        name: name.unwrap_or_default(),
        turn,
        pieces,
        copies,
        chart,
    }))
}

/// `20000` (thousandths of a percent) or `20%`, as a share.
fn share(value: Option<&str>) -> f64 {
    let Some(v) = value.map(str::trim) else {
        return 0.0;
    };
    let share = match v.strip_suffix('%') {
        Some(percent) => percent.parse::<f64>().map(|p| p / 100.0),
        None => v.parse::<f64>().map(|n| n / 100_000.0),
    };
    share.ok().filter(|s| s.is_finite()).unwrap_or(0.0)
}

/// What a drawing part held when the file was opened.
#[derive(Debug, Clone)]
pub(crate) struct AsOpened {
    pub(crate) part: Arc<str>,
    /// As the engine got them.
    pub(crate) drawn: fs_calc::Drawings,
    /// One of them is sized by cells it doesn't follow.
    pub(crate) needs_sizes: bool,
}

/// Any of them takes sizes to place.
pub(crate) fn need_sizes(raws: &[Raw]) -> bool {
    raws.iter().any(|r| r.anchor.needs_sizes())
}

/// The objects of part `part` for the engine; `chart` reads theirs.
pub(crate) fn resolve(
    raws: Vec<Raw>,
    part: &Arc<str>,
    grid: &dyn Grid,
    chart: &dyn Fn(RawChart) -> Chart,
) -> Vec<Drawn> {
    (0..)
        .zip(raws)
        .map(|(index, raw)| {
            let chart = raw.chart.map(|c| Arc::new(chart(c)));
            Drawn {
                id: next_id(),
                name: raw.name.as_str().into(),
                anchor: raw.anchor.resolve(grid),
                turn: raw.turn,
                pieces: raw.pieces.into(),
                origin: Some(Origin {
                    part: part.clone(),
                    index,
                    copy: false,
                }),
                // A chart we can't hold stays where it is.
                copies: raw.copies && chart.as_ref().is_none_or(|c| c.part.is_some()),
                chart,
            }
        })
        .collect()
}

// ----- Writing -------------------------------------------------------------

/// A drawing part of the opened file, to take objects from.
pub(crate) struct Part {
    text: String,
    top: xml::Top,
    raws: Vec<Raw>,
    rels: Vec<Rel>,
    dir: String,
}

impl Part {
    pub(crate) fn new(path: &str, text: String, rels: Vec<Rel>) -> Result<Part, String> {
        Ok(Part {
            top: xml::top(&text)?,
            raws: parse(&text, path, &rels)?,
            dir: xml::folder(path).to_owned(),
            text,
            rels,
        })
    }
}

/// A drawing as it is written.
pub(crate) struct Written {
    pub(crate) text: String,
    pub(crate) rels: Vec<Rel>,
}

/// Reads a drawing part of the opened file.
pub(crate) type ReadPart<'a> = Box<dyn FnMut(&str) -> Result<Part, String> + 'a>;

/// Puts drawings together.
pub(crate) struct Composer<'a> {
    /// The opened file's drawing parts, read once.
    pub(crate) parts: HashMap<Arc<str>, Rc<Part>>,
    pub(crate) read: ReadPart<'a>,
    /// Where each inserted image goes, by its id.
    pub(crate) images: BTreeMap<u64, (String, Arc<fs_calc::drawing::NewImage>)>,
    /// The number of the next image part.
    pub(crate) next_image: u32,
    /// The parts of the charts we hold, by the object's id.
    pub(crate) charts: &'a HashMap<u64, String>,
}

/// A drawing being written.
struct Target<'r> {
    path: &'r str,
    /// Prefixes its root declares.
    root_attrs: Vec<(String, String)>,
    rels: Vec<Rel>,
    /// Every object's number in it is its own.
    next_shape: u32,
    /// The images already given a relationship here.
    ids: HashMap<String, String>,
}

impl Target<'_> {
    /// The id of a relationship to part `path`.
    fn image_rel(&mut self, path: &str) -> String {
        let target = format!("/{}", encode_target(path));
        self.rel(IMAGE_REL, &target, false, path)
    }

    /// The id of a relationship to chart part `path`.
    fn chart_rel(&mut self, path: &str) -> String {
        let target = format!("/{}", encode_target(path));
        self.rel(CHART_REL, &target, false, path)
    }

    /// Declarations of our prefixes, where its root has others.
    fn declare(&self) -> String {
        let mut declare = String::new();
        for (prefix, uri) in [("xdr", XDR_NS), ("a", A_NS)] {
            let key = format!("xmlns:{prefix}");
            if !self.root_attrs.iter().any(|(k, v)| *k == key && v == uri) {
                declare.push_str(&format!(" xmlns:{prefix}=\"{uri}\""));
            }
        }
        declare
    }

    fn rel(&mut self, rel_type: &str, target: &str, external: bool, key: &str) -> String {
        let key = format!("{rel_type} {key}");
        if let Some(id) = self.ids.get(&key) {
            return id.clone();
        }
        let dir = xml::folder(self.path);
        let same = self.rels.iter().find(|r| {
            r.rel_type == rel_type
                && r.external == external
                && (r.target == target
                    || !external
                        && xml::resolve(dir, &r.target).as_deref()
                            == target.strip_prefix('/').map(decoded).as_deref())
        });
        let id = match same {
            Some(rel) => rel.id.clone(),
            None => {
                let taken = |id: &str| self.rels.iter().any(|r| r.id == id);
                let free = (1..).map(|n| format!("rId{n}")).find(|id| !taken(id));
                let id = free.unwrap_or_default();
                self.rels.push(Rel {
                    id: id.clone(),
                    rel_type: rel_type.to_owned(),
                    target: target.to_owned(),
                    external,
                });
                id
            }
        };
        self.ids.insert(key, id.clone());
        id
    }
}

fn decoded(target: &str) -> String {
    xml::resolve("", target).unwrap_or_default()
}

impl Composer<'_> {
    fn part(&mut self, path: &Arc<str>) -> Result<Rc<Part>, String> {
        if let Some(part) = self.parts.get(path) {
            return Ok(part.clone());
        }
        let part = Rc::new((self.read)(path)?);
        self.parts.insert(path.clone(), part.clone());
        Ok(part)
    }

    /// The path in the package of the image of a picture.
    fn image_path(&mut self, media: &Media) -> String {
        match media {
            Media::Part(path) => path.to_string(),
            Media::New(image) => {
                if let Some((path, _)) = self.images.get(&image.id) {
                    return path.clone();
                }
                let path = format!("xl/media/image{}.{}", self.next_image, image.ext);
                self.next_image += 1;
                self.images.insert(image.id, (path.clone(), image.clone()));
                path
            }
        }
    }

    /// The drawing part at `path` holding `drawn`; `own`: the file's part
    /// there, if it has one.
    pub(crate) fn compose(
        &mut self,
        path: &str,
        own: Option<&Arc<str>>,
        drawn: &[Drawn],
        sizes: &Sizes,
    ) -> Result<Written, String> {
        let own = match own {
            Some(p) => Some((p.clone(), self.part(p)?)),
            None => None,
        };
        let blank;
        let (text, top, rels) = match &own {
            Some((_, p)) => (p.text.as_str(), p.top.clone(), p.rels.clone()),
            None => {
                blank = format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
                     <xdr:wsDr xmlns:xdr=\"{XDR_NS}\" xmlns:a=\"{A_NS}\"></xdr:wsDr>"
                );
                (blank.as_str(), xml::top(&blank)?, Vec::new())
            }
        };
        let mut target = Target {
            path,
            next_shape: shape_ids(text).into_iter().max().unwrap_or(1) + 1,
            root_attrs: top.root_attrs.clone(),
            rels,
            ids: HashMap::new(),
        };
        let mut objects = String::new();
        for d in drawn {
            let chart = self.charts.get(&d.id);
            let Some(origin) = &d.origin else {
                objects.push_str(&match chart {
                    Some(path) => new_chart(d, path, &mut target, sizes),
                    None => self.new_picture(d, &mut target, sizes),
                });
                continue;
            };
            let here = own.as_ref().is_some_and(|(p, _)| *p == origin.part);
            let part = self.part(&origin.part)?;
            let Some(raw) = usize::try_from(origin.index)
                .ok()
                .and_then(|i| part.raws.get(i))
            else {
                return Err(format!("{} lost an object", origin.part));
            };
            let source = &part.text[raw.span.0..raw.span.1];
            let still = raw.anchor.says(&d.anchor, sizes);
            let chart = raw.chart.as_ref().zip(chart);
            let same_chart = chart.is_none_or(|(was, path)| was.path == *path);
            let renamed = raw.name != *d.name;
            if still && here && !origin.copy && same_chart && !renamed {
                objects.push_str(source);
                continue;
            }
            let mut change = Rewrite {
                place: (!still).then_some((&d.anchor, sizes as &dyn Grid)),
                name: renamed.then_some((raw.name.as_str(), &*d.name)),
                ..Rewrite::default()
            };
            if !here || origin.copy {
                for id in shape_ids(source) {
                    change
                        .shapes
                        .insert(id.to_string(), target.next_shape.to_string());
                    target.next_shape += 1;
                }
            }
            if !here {
                for rel in &part.rels {
                    if !rel.external || source.contains(&format!("\"{}\"", rel.id)) {
                        let used = source.contains(&format!("\"{}\"", rel.id));
                        if !used {
                            continue;
                        }
                        let (to, key) = if rel.external {
                            (rel.target.clone(), rel.target.clone())
                        } else {
                            let path = xml::resolve(&part.dir, &rel.target).unwrap_or_default();
                            (format!("/{}", encode_target(&path)), path)
                        };
                        let id = target.rel(&rel.rel_type, &to, rel.external, &key);
                        change.rels.insert(rel.id.clone(), id);
                    }
                }
                // Prefixes its old root declared for it.
                for (key, uri) in &part.top.root_attrs {
                    let known = target.root_attrs.iter().any(|(k, v)| k == key && v == uri);
                    if key.starts_with("xmlns") && !known {
                        change
                            .declare
                            .push_str(&format!(" {key}=\"{}\"", xml::escape(uri)));
                    }
                }
            }
            if let Some((was, path)) = chart {
                let id = target.chart_rel(path);
                change.rels.insert(was.rel.clone(), id);
            }
            objects.push_str(&change.apply(source)?);
        }
        let (tag_start, tag_end) = top.root_tag;
        let tag = &text[tag_start..tag_end];
        let body = match tag.strip_suffix("/>") {
            Some(open) => {
                let name = open[1..]
                    .split(|c: char| c.is_whitespace())
                    .next()
                    .unwrap_or_default();
                format!("{}{open}>{objects}</{name}>", &text[..tag_start])
            }
            None => format!("{}{objects}{}", &text[..tag_end], &text[top.root_end..]),
        };
        // Relationships nothing uses any more go, and then their parts.
        let used = used_ids(&body)?;
        target.rels.retain(|r| used.contains(&r.id));
        Ok(Written {
            text: body,
            rels: target.rels,
        })
    }

    /// An inserted picture, as Excel writes it.
    fn new_picture(&mut self, d: &Drawn, target: &mut Target<'_>, sizes: &Sizes) -> String {
        let declare = target.declare();
        let mut pictures = String::new();
        for piece in d.pieces.iter() {
            let id = target.next_shape;
            target.next_shape += 1;
            let image = self.image_path(&piece.image);
            let image = target.image_rel(&image);
            let svg = piece.svg.as_ref().map(|svg| {
                let path = self.image_path(svg);
                let id = target.image_rel(&path);
                format!(
                    "<a:extLst><a:ext uri=\"{SVG_EXT}\"><asvg:svgBlip xmlns:asvg=\"{SVG_NS}\" \
                     r:embed=\"{id}\"/></a:ext></a:extLst>"
                )
            });
            let crop = if piece.crop == [0.0; 4] {
                String::new()
            } else {
                let [l, t, r, b] = piece.crop.map(|s| (s * 100_000.0).round() as i64);
                format!("<a:srcRect l=\"{l}\" t=\"{t}\" r=\"{r}\" b=\"{b}\"/>")
            };
            let frame = d.frame(sizes);
            let mut turned = String::new();
            if d.turn.degrees != 0.0 {
                let rot = (d.turn.degrees.rem_euclid(360.0) * PER_DEGREE).round() as i64;
                turned.push_str(&format!(" rot=\"{rot}\""));
            }
            for (on, name) in [(d.turn.flip_h, "flipH"), (d.turn.flip_v, "flipV")] {
                if on {
                    turned.push_str(&format!(" {name}=\"1\""));
                }
            }
            pictures.push_str(&format!(
                "<xdr:pic><xdr:nvPicPr><xdr:cNvPr id=\"{id}\" name=\"{}\"/><xdr:cNvPicPr>\
                 <a:picLocks noChangeAspect=\"1\"/></xdr:cNvPicPr></xdr:nvPicPr><xdr:blipFill>\
                 <a:blip xmlns:r=\"{REL_NS}\" r:embed=\"{image}\">{}</a:blip>{crop}<a:stretch>\
                 <a:fillRect/></a:stretch></xdr:blipFill><xdr:spPr><a:xfrm{turned}>\
                 <a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm>\
                 <a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></xdr:spPr></xdr:pic>",
                xml::escape(&d.name),
                svg.unwrap_or_default(),
                frame.x,
                frame.y,
                frame.w,
                frame.h,
            ));
        }
        let placed = Placed::new(&d.anchor, sizes, "twoCellAnchor", "xdr:");
        format!(
            "<xdr:{}{}{declare}>{}{pictures}<xdr:clientData/></xdr:{0}>",
            placed.name, placed.attrs, placed.position
        )
    }
}

/// An inserted chart, as Excel writes it; `path`: its part.
fn new_chart(d: &Drawn, path: &str, target: &mut Target<'_>, sizes: &Sizes) -> String {
    let declare = target.declare();
    let rel = target.chart_rel(path);
    let id = target.next_shape;
    target.next_shape += 1;
    let placed = Placed::new(&d.anchor, sizes, "twoCellAnchor", "xdr:");
    format!(
        "<xdr:{}{}{declare}>{}<xdr:graphicFrame macro=\"\"><xdr:nvGraphicFramePr><xdr:cNvPr \
         id=\"{id}\" name=\"{}\"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off \
         x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/></xdr:xfrm><a:graphic><a:graphicData \
         uri=\"{CHART_NS}\"><c:chart xmlns:c=\"{CHART_NS}\" xmlns:r=\"{REL_NS}\" r:id=\"{rel}\"/>\
         </a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:{0}>",
        placed.name,
        placed.attrs,
        placed.position,
        xml::escape(&d.name)
    )
}

/// The numbers of the objects (`<cNvPr id>`) in `text`, in order.
fn shape_ids(text: &str) -> Vec<u32> {
    text.match_indices("cNvPr ")
        .filter_map(|(at, _)| {
            let tag = &text[at..];
            let tag = &tag[..tag.find('>')?];
            let id = tag.split(" id=").nth(1)?;
            let quote = id.chars().next()?;
            id[1..].split(quote).next()?.parse().ok()
        })
        .collect()
}

/// The relationship ids `text` uses.
pub(crate) fn used_ids(text: &str) -> Result<HashSet<String>, String> {
    let mut reader = Reader::from_str(text);
    let mut used = HashSet::new();
    loop {
        match reader
            .read_event()
            .map_err(|e| format!("bad drawing: {e}"))?
        {
            Event::Start(tag) | Event::Empty(tag) => {
                for (key, value) in xml::attrs(&tag) {
                    if key.contains(':') && !key.starts_with("xmlns") {
                        used.insert(value);
                    }
                }
            }
            Event::Eof => return Ok(used),
            _ => {}
        }
    }
}

/// An anchor as the file has it.
struct Placed {
    /// The element, and its `editAs`.
    name: &'static str,
    attrs: &'static str,
    /// What says where it is.
    position: String,
}

impl Placed {
    /// `kind`: the element it was, kept when it can say as much; `p`: the
    /// prefix with its colon.
    fn new(anchor: &Anchor, grid: &dyn Grid, kind: &str, p: &str) -> Placed {
        let point = |tag: &str, c: CellPoint| {
            format!(
                "<{p}{tag}><{p}col>{}</{p}col><{p}colOff>{}</{p}colOff><{p}row>{}</{p}row>\
                 <{p}rowOff>{}</{p}rowOff></{p}{tag}>",
                c.col - 1,
                c.dx,
                c.row - 1,
                c.dy
            )
        };
        let size = |w: i64, h: i64| format!("<{p}ext cx=\"{w}\" cy=\"{h}\"/>");
        let until = |from: CellPoint, w: i64, h: i64| {
            let x = grid.start(Axis::Cols, from.col)
                + from.dx.min(grid.size(Axis::Cols, from.col).max(0));
            let y = grid.start(Axis::Rows, from.row)
                + from.dy.min(grid.size(Axis::Rows, from.row).max(0));
            point_at(grid, x + w, y + h)
        };
        match *anchor {
            Anchor::TwoCell { from, to } => Placed {
                name: "twoCellAnchor",
                attrs: "",
                position: point("from", from) + &point("to", to),
            },
            Anchor::OneCell { from, w, h } if kind == "oneCellAnchor" => Placed {
                name: "oneCellAnchor",
                attrs: "",
                position: point("from", from) + &size(w, h),
            },
            Anchor::OneCell { from, w, h } => Placed {
                name: "twoCellAnchor",
                attrs: " editAs=\"oneCell\"",
                position: point("from", from) + &point("to", until(from, w, h)),
            },
            Anchor::Absolute(f) if kind == "absoluteAnchor" => Placed {
                name: "absoluteAnchor",
                attrs: "",
                position: format!("<{p}pos x=\"{}\" y=\"{}\"/>{}", f.x, f.y, size(f.w, f.h)),
            },
            Anchor::Absolute(f) => {
                let from = point_at(grid, f.x, f.y);
                Placed {
                    name: "twoCellAnchor",
                    attrs: " editAs=\"absolute\"",
                    position: point("from", from) + &point("to", until(from, f.w, f.h)),
                }
            }
        }
    }
}

/// What changes in an object's XML; the rest stays as it was written.
#[derive(Default)]
struct Rewrite<'a> {
    place: Option<(&'a Anchor, &'a dyn Grid)>,
    /// Its name, and the new one.
    name: Option<(&'a str, &'a str)>,
    /// New object numbers and relationship ids, by the old.
    shapes: HashMap<String, String>,
    rels: HashMap<String, String>,
    /// Declarations for its first tag.
    declare: String,
}

impl Rewrite<'_> {
    fn apply(&self, text: &str) -> Result<String, String> {
        let mut reader = Reader::from_str(text);
        let mut out = String::with_capacity(text.len() + 256);
        // Open elements: their local names, and the end tag when renamed.
        let mut open: Vec<(String, Option<String>)> = Vec::new();
        let mut skipping = 0usize;
        let mut first = true;
        loop {
            let before = usize::try_from(reader.buffer_position()).unwrap_or(0);
            let event = reader
                .read_event()
                .map_err(|e| format!("bad drawing: {e}"))?;
            let after = usize::try_from(reader.buffer_position()).unwrap_or(0);
            let raw = text.get(before..after).ok_or("bad XML positions")?;
            let empty = matches!(event, Event::Empty(_));
            match event {
                Event::Start(tag) | Event::Empty(tag) => {
                    if skipping > 0 {
                        skipping += usize::from(!empty);
                        continue;
                    }
                    let qualified = tag.name().0;
                    let local = xml::local(qualified);
                    let in_anchor = open.last().is_some_and(|(n, _)| is_anchor(n));
                    if self.place.is_some()
                        && in_anchor
                        && matches!(local, "from" | "to" | "ext" | "pos")
                    {
                        skipping = usize::from(!empty);
                        continue;
                    }
                    let attrs = xml::attrs(&tag);
                    let mut end = None;
                    let mut tag = match self.place {
                        Some((anchor, grid)) if is_anchor(local) => {
                            let p = &qualified[..qualified.len() - local.len()];
                            let placed = Placed::new(anchor, grid, local, p);
                            end = Some(format!("</{p}{}>", placed.name));
                            let others: String = attrs
                                .iter()
                                .filter(|(k, _)| k != "editAs")
                                .map(|(k, v)| format!(" {k}=\"{}\"", xml::escape(v)))
                                .collect();
                            format!(
                                "<{p}{}{}{others}>{}",
                                placed.name, placed.attrs, placed.position
                            )
                        }
                        _ => self.changed_tag(raw, local, &attrs)?,
                    };
                    if std::mem::take(&mut first) && !self.declare.is_empty() {
                        let name_end = tag
                            .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
                            .unwrap_or(tag.len());
                        tag.insert_str(name_end, &self.declare);
                    }
                    out.push_str(&tag);
                    if !empty {
                        open.push((local.to_owned(), end));
                    }
                }
                Event::End(_) => {
                    if skipping > 0 {
                        skipping -= 1;
                        continue;
                    }
                    match open.pop() {
                        Some((_, Some(end))) => out.push_str(&end),
                        _ => out.push_str(raw),
                    }
                }
                Event::Eof => return Ok(out),
                _ if skipping > 0 => {}
                _ => out.push_str(raw),
            }
        }
    }

    fn changed_tag(
        &self,
        raw: &str,
        local: &str,
        attrs: &[(String, String)],
    ) -> Result<String, String> {
        let mut values = Vec::new();
        for (key, value) in attrs {
            let new = if key == "id" && matches!(local, "cNvPr" | "stCxn" | "endCxn") {
                self.shapes.get(value).cloned()
            } else if key == "name" && local == "cNvPr" {
                let (old, new) = self.name.unwrap_or_default();
                (value == old && old != new).then(|| new.to_owned())
            } else if key.contains(':') && !key.starts_with("xmlns") {
                self.rels.get(value).cloned()
            } else {
                None
            };
            if let Some(new) = new {
                values.push((key.clone(), new));
            }
        }
        if values.is_empty() {
            return Ok(raw.to_owned());
        }
        set_attrs(raw, attrs, &values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs_calc::drawing::{EMU_PER_PT, NewImage};
    use fs_calc::{Engine, IronCalcEngine};

    fn ok<T, E: std::fmt::Display>(r: Result<T, E>) -> T {
        r.unwrap_or_else(|e| panic!("{e}"))
    }

    fn sizes() -> Sizes {
        ok(ok(IronCalcEngine::new_empty()).sizes(0))
    }

    fn rel(id: &str, kind: &str, target: &str) -> Rel {
        Rel {
            id: id.to_owned(),
            rel_type: format!(
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}"
            ),
            target: target.to_owned(),
            external: kind == "hyperlink",
        }
    }

    fn end(tag: &str, col: u32, dx: i64, row: u32, dy: i64) -> String {
        format!(
            "<xdr:{tag}><xdr:col>{col}</xdr:col><xdr:colOff>{dx}</xdr:colOff>\
             <xdr:row>{row}</xdr:row><xdr:rowOff>{dy}</xdr:rowOff></xdr:{tag}>"
        )
    }

    fn pic(id: u32, name: &str, blip: &str, xfrm: &str) -> String {
        format!(
            "<xdr:pic><xdr:nvPicPr><xdr:cNvPr id=\"{id}\" name=\"{name}\"/><xdr:cNvPicPr/>\
             </xdr:nvPicPr><xdr:blipFill><a:blip r:embed=\"{blip}\"/><a:srcRect l=\"20000\" \
             t=\"10%\"/></xdr:blipFill><xdr:spPr>{xfrm}</xdr:spPr></xdr:pic>"
        )
    }

    fn drawing(objects: &[String]) -> String {
        format!(
            "<?xml version=\"1.0\"?><xdr:wsDr xmlns:xdr=\"{XDR_NS}\" xmlns:a=\"{A_NS}\" \
             xmlns:r=\"{REL_NS}\">{}</xdr:wsDr>",
            objects.concat()
        )
    }

    const PATH: &str = "xl/drawings/drawing1.xml";

    /// A picture of each kind of anchor, a chart and a group.
    fn sample() -> (String, Vec<Rel>) {
        let turned = "<a:xfrm rot=\"5400000\" flipH=\"1\"><a:off x=\"0\" y=\"0\"/>\
                      <a:ext cx=\"5\" cy=\"5\"/></a:xfrm>";
        let objects = [
            format!(
                "<xdr:twoCellAnchor>{}{}{}<xdr:clientData/></xdr:twoCellAnchor>",
                end("from", 1, 100, 2, 200),
                end("to", 3, 0, 5, 50),
                pic(2, "Picture 1", "rId1", turned)
            ),
            format!(
                "<xdr:twoCellAnchor editAs=\"oneCell\">{}{}{}<xdr:clientData/></xdr:twoCellAnchor>",
                end("from", 0, 0, 0, 0),
                end("to", 1, 9525, 1, 19050),
                pic(3, "Picture 2", "rId2", "")
            ),
            format!(
                "<xdr:oneCellAnchor>{}<xdr:ext cx=\"127000\" cy=\"254000\"/>{}<xdr:clientData/>\
                 </xdr:oneCellAnchor>",
                end("from", 4, 5, 6, 7),
                pic(4, "Picture 3", "rId1", "")
            ),
            format!(
                "<xdr:twoCellAnchor>{}{}<xdr:graphicFrame macro=\"\"><xdr:nvGraphicFramePr>\
                 <xdr:cNvPr id=\"5\" name=\"Chart 4\"/></xdr:nvGraphicFramePr><a:graphic>\
                 <a:graphicData><c:chart xmlns:c=\"c\" r:id=\"rId3\"/></a:graphicData></a:graphic>\
                 </xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor>",
                end("from", 5, 0, 5, 0),
                end("to", 9, 0, 9, 0)
            ),
            format!(
                "<xdr:absoluteAnchor><xdr:pos x=\"100\" y=\"200\"/><xdr:ext cx=\"1000\" \
                 cy=\"2000\"/><xdr:grpSp><xdr:nvGrpSpPr><xdr:cNvPr id=\"6\" name=\"Group 5\"/>\
                 </xdr:nvGrpSpPr><xdr:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"9\" \
                 cy=\"9\"/><a:chOff x=\"100\" y=\"100\"/><a:chExt cx=\"200\" cy=\"400\"/></a:xfrm>\
                 </xdr:grpSpPr>{}</xdr:grpSp><xdr:clientData/></xdr:absoluteAnchor>",
                pic(
                    7,
                    "Picture 6",
                    "rId2",
                    "<a:xfrm><a:off x=\"150\" y=\"200\"/><a:ext cx=\"50\" cy=\"200\"/></a:xfrm>"
                )
            ),
        ];
        let rels = vec![
            rel("rId1", "image", "../media/image1.png"),
            rel("rId2", "image", "../media/image2.jpeg"),
            rel("rId3", "chart", "../charts/chart1.xml"),
        ];
        (drawing(&objects), rels)
    }

    fn opened() -> Vec<Drawn> {
        let (text, rels) = sample();
        let raws = ok(parse(&text, PATH, &rels));
        resolve(raws, &PATH.into(), &sizes(), &|c| {
            let mut chart = Chart::placeholder("Chart");
            chart.part = Some(c.path.into());
            chart
        })
    }

    fn compose(path: &str, own: bool, drawn: &[Drawn]) -> (Written, Vec<String>) {
        let charts = drawn.iter().filter(|d| d.chart.is_some());
        let charts = charts
            .map(|d| {
                let copy = d.origin.as_ref().is_none_or(|o| o.copy);
                let n = if copy { 9 } else { 1 };
                (d.id, format!("xl/charts/chart{n}.xml"))
            })
            .collect();
        let mut composer = Composer {
            charts: &charts,
            parts: HashMap::new(),
            read: Box::new(|p| {
                let (text, rels) = sample();
                assert_eq!(p, PATH);
                Part::new(p, text, rels)
            }),
            images: BTreeMap::new(),
            next_image: 3,
        };
        let part: Arc<str> = PATH.into();
        let written = ok(composer.compose(path, own.then_some(&part), drawn, &sizes()));
        // What is written reads back.
        ok(parse(&written.text, path, &written.rels));
        let images = composer.images.into_values().map(|(p, _)| p).collect();
        (written, images)
    }

    #[test]
    fn every_kind_of_object_is_read() {
        let drawn = opened();
        let names: Vec<&str> = drawn.iter().map(|d| &*d.name).collect();
        assert_eq!(
            names,
            ["Picture 1", "Picture 2", "Picture 3", "Chart 4", "Group 5"]
        );
        let first = &drawn[0];
        assert_eq!(
            first.anchor,
            Anchor::TwoCell {
                from: CellPoint {
                    row: 3,
                    col: 2,
                    dx: 100,
                    dy: 200
                },
                to: CellPoint {
                    row: 6,
                    col: 4,
                    dx: 0,
                    dy: 50
                }
            }
        );
        assert_eq!(
            first.turn,
            Turn {
                degrees: 90.0,
                flip_h: true,
                flip_v: false
            }
        );
        assert_eq!(first.pieces[0].crop, [0.2, 0.1, 0.0, 0.0]);
        assert_eq!(
            first.pieces[0].image,
            Media::Part("xl/media/image1.png".into())
        );
        // One wide column and a pixel; a 20-pixel row and two.
        assert!(matches!(
            drawn[1].anchor,
            Anchor::OneCell { w, h, .. } if (w, h) == (65 * EMU_PER_PX, 22 * EMU_PER_PX)
        ));
        assert!(matches!(
            drawn[2].anchor,
            Anchor::OneCell { w, h, .. } if (w, h) == (10 * EMU_PER_PT, 20 * EMU_PER_PT)
        ));
        assert!(drawn[3].chart.is_some() && drawn[3].copies);
        assert_eq!(drawn[4].pieces[0].frame, [0.25, 0.25, 0.25, 0.5]);
        assert!(drawn[4].copies);
    }

    #[test]
    fn unchanged_objects_are_written_as_they_were() {
        let (text, rels) = sample();
        let (written, _) = compose(PATH, true, &opened());
        assert_eq!(written.text, text);
        assert_eq!(written.rels, rels);
    }

    #[test]
    fn a_moved_object_keeps_all_but_its_place() {
        let mut drawn = opened();
        let sizes = sizes();
        drawn[0].anchor = drawn[0].anchor.moved_by(10, 1);
        drawn[2].anchor = drawn[2].anchor.moved_by(1, 0);
        let frame = drawn[1].anchor.frame(&sizes);
        drawn[1].anchor = Anchor::new(Placement::MoveAndSize, frame, &sizes);
        drawn[3].anchor = drawn[3].anchor.moved_by(1, 1);
        let (written, _) = compose(PATH, true, &drawn);
        let raws = ok(parse(&written.text, PATH, &written.rels));
        for (raw, d) in raws.iter().zip(&drawn) {
            assert_eq!(raw.anchor.resolve(&sizes), d.anchor, "{}", d.name);
        }
        let t = &written.text;
        assert!(t.contains("flipH=\"1\"") && t.contains("<xdr:oneCellAnchor>"));
        assert!(t.contains("<c:chart xmlns:c=\"c\" r:id=\"rId3\"/>"));
        assert!(!t.contains("editAs"), "it sizes with cells now");
        // The group didn't move: the very same text.
        let (original, _) = sample();
        let group = &original[original.find("<xdr:absoluteAnchor>").unwrap_or(0)..];
        assert!(t.ends_with(group));
    }

    #[test]
    fn deleted_objects_take_their_relationships() {
        let drawn = opened();
        let (written, _) = compose(PATH, true, &drawn[1..2]);
        assert!(!written.text.contains("Picture 1") && written.text.contains("Picture 2"));
        let ids: Vec<&str> = written.rels.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["rId2"]);
        let (none, _) = compose(PATH, true, &[]);
        assert!(none.rels.is_empty());
    }

    #[test]
    fn copies_get_numbers_of_their_own() {
        let mut drawn = opened();
        drawn.push(drawn[0].copy_at(drawn[0].anchor));
        let group = drawn[4].copy_at(drawn[4].anchor);
        drawn.push(group);
        let (written, _) = compose(PATH, true, &drawn);
        assert_eq!(
            shape_ids(&written.text),
            [2, 3, 4, 5, 6, 7, 8, 9, 10],
            "no number twice"
        );
        assert_eq!(written.rels.len(), 3);
    }

    #[test]
    fn objects_go_to_another_sheet_with_their_images() {
        let drawn = opened();
        let there = [drawn[2].copy_at(drawn[2].anchor), drawn[1].clone()];
        let (written, _) = compose("xl/drawings/drawing9.xml", false, &there);
        let targets: Vec<&str> = written.rels.iter().map(|r| r.target.as_str()).collect();
        assert_eq!(targets, ["/xl/media/image1.png", "/xl/media/image2.jpeg"]);
        assert!(written.text.contains("xmlns:r="));
        let back = ok(parse(
            &written.text,
            "xl/drawings/drawing9.xml",
            &written.rels,
        ));
        assert_eq!(back[0].pieces, &*there[0].pieces);
        assert_eq!(back[1].pieces, &*there[1].pieces);
    }

    #[test]
    fn inserted_pictures_are_written_as_excel_writes_them() {
        let sizes = sizes();
        let frame = Frame {
            x: 70 * EMU_PER_PX,
            y: 75 * EMU_PER_PX,
            w: 200 * EMU_PER_PX,
            h: 100 * EMU_PER_PX,
        };
        let png = NewImage::new("png", vec![1]);
        let svg = NewImage::new("svg", vec![2]);
        let turn = Turn {
            degrees: 90.0,
            ..Turn::default()
        };
        let piece = Piece::whole(Media::New(png), Some(Media::New(svg)));
        let a = Drawn::picture("A & B", Anchor::Absolute(frame), turn, piece).at_frame(
            frame,
            Placement::Move,
            &sizes,
        );
        let b = a.copy_at(a.anchor);
        let (written, images) = compose(PATH, false, &[a.clone(), b]);
        assert_eq!(images, ["xl/media/image3.png", "xl/media/image4.svg"]);
        assert_eq!(written.rels.len(), 2, "both pictures share the images");
        let back = ok(parse(&written.text, PATH, &written.rels));
        assert_eq!(back[0].name, "A & B");
        assert_eq!(back[0].turn, turn);
        assert!(back[0].pieces[0].svg.is_some());
        assert!(back[0].anchor.says(&a.anchor, &sizes));
        let box_ = a.anchor.frame(&sizes);
        assert_eq!((box_.w, box_.h), (frame.h, frame.w), "anchored on its side");
        assert_eq!(a.frame(&sizes), frame);
        assert!(written.text.contains("editAs=\"oneCell\""));
        assert!(written.text.contains("rot=\"5400000\""));
    }
}
