//! Pictures over the cells: where they and their handles are, what is
//! under the pointer, what a handle dragged makes of them, and how they are
//! drawn. Places are points on the sheet (from the top left corner of A1,
//! nothing scrolled); a pane adds its own offset.

use std::sync::Arc;

use crate::scene::{Item, Rect, Role};

/// How a picture is turned around its middle: clockwise degrees, after
/// mirroring.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Turn {
    pub degrees: f64,
    pub flip_h: bool,
    pub flip_v: bool,
}

impl Turn {
    fn is_none(&self) -> bool {
        *self == Self::default()
    }
}

/// One image of a picture (a group has several).
#[derive(Debug, Clone, PartialEq)]
pub struct PieceView {
    /// Before it is turned, inside the unturned picture.
    pub rect: Rect,
    pub turn: Turn,
    /// What to draw, one over the other: a smaller copy stays under the
    /// right one until that is ready. Empty while nothing is.
    pub images: Vec<Arc<str>>,
    /// It can't be shown: a frame stands for it.
    pub missing: bool,
}

/// A chart as it was worked out.
#[derive(Debug, Clone, PartialEq)]
pub struct ChartView {
    /// From its top left corner.
    pub items: Arc<[Item]>,
    /// The size it was worked out for: stretched until it is for another.
    pub size: (f64, f64),
}

/// A picture as the grid draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct PictureView {
    /// Before it is turned.
    pub rect: Rect,
    pub turn: Turn,
    pub pieces: Vec<PieceView>,
    /// A chart, instead.
    pub chart: Option<ChartView>,
    /// Its outline and handles show.
    pub selected: bool,
}

/// A handle of a selected picture: -1, 0 or 1 across and down (never both
/// 0), from its middle.
pub type Handle = (i8, i8);

const HANDLES: [Handle; 8] = [
    (-1, -1),
    (1, -1),
    (1, 1),
    (-1, 1),
    (0, -1),
    (1, 0),
    (0, 1),
    (-1, 0),
];

/// The radius of a handle, and how near to its middle a press takes it.
pub const HANDLE_RADIUS: f64 = 4.5;
const HANDLE_GRAB: f64 = 7.0;

/// Sides shorter than this have no handle in their middle.
const ROOM_FOR_MIDDLE: f64 = 24.0;

/// The least a picture is resized to.
const MIN_SIDE: f64 = 1.0;

fn turned((x, y): (f64, f64), degrees: f64) -> (f64, f64) {
    if degrees == 0.0 {
        return (x, y);
    }
    let (sin, cos) = degrees.to_radians().sin_cos();
    (x * cos - y * sin, x * sin + y * cos)
}

fn middle(r: &Rect) -> (f64, f64) {
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}

/// (`x`, `y`) from the middle of `r`, with the turn taken out.
fn local(r: &Rect, degrees: f64, x: f64, y: f64) -> (f64, f64) {
    let (cx, cy) = middle(r);
    turned((x - cx, y - cy), -degrees)
}

/// The box around `r` turned by `degrees`.
pub fn turned_bounds(r: &Rect, degrees: f64) -> Rect {
    if degrees == 0.0 {
        return *r;
    }
    let (sin, cos) = degrees.to_radians().sin_cos();
    let w = (r.w * cos).abs() + (r.h * sin).abs();
    let h = (r.w * sin).abs() + (r.h * cos).abs();
    let (cx, cy) = middle(r);
    Rect::new(cx - w / 2.0, cy - h / 2.0, w, h)
}

/// Whether (`x`, `y`) is on `r` turned by `degrees`.
pub fn is_on(r: &Rect, degrees: f64, x: f64, y: f64) -> bool {
    let (lx, ly) = local(r, degrees, x, y);
    lx.abs() <= r.w / 2.0 && ly.abs() <= r.h / 2.0
}

/// The handles `r` has room for.
fn handles(r: &Rect, unit: f64) -> impl Iterator<Item = Handle> {
    let (w, h) = (r.w / unit, r.h / unit);
    HANDLES.into_iter().filter(move |&(hx, hy)| {
        (hx != 0 || w >= ROOM_FOR_MIDDLE) && (hy != 0 || h >= ROOM_FOR_MIDDLE)
    })
}

/// The handle of `r` at (`x`, `y`): the nearest one in reach. `unit`: a
/// point of the screen there.
pub fn handle_at(r: &Rect, degrees: f64, x: f64, y: f64, unit: f64) -> Option<Handle> {
    let (lx, ly) = local(r, degrees, x, y);
    handles(r, unit)
        .map(|h| {
            let dx = lx - f64::from(h.0) * r.w / 2.0;
            let dy = ly - f64::from(h.1) * r.h / 2.0;
            (h, dx.hypot(dy))
        })
        .filter(|&(_, far)| far <= HANDLE_GRAB * unit)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(h, _)| h)
}

/// Which way the pointer's arrows point over `handle`: the eighth of a turn
/// from "left and right", clockwise (0..4).
pub fn handle_direction(handle: Handle, degrees: f64) -> u8 {
    let angle = f64::from(handle.1).atan2(f64::from(handle.0)).to_degrees() + degrees;
    // 0..4 after the remainder.
    (angle / 45.0).round().rem_euclid(4.0) as u8
}

/// `r` with `handle` dragged to (`x`, `y`): the opposite side stays (with
/// `centered`, the middle does); with `keep`, a corner keeps the
/// proportions.
pub fn resized(
    r: &Rect,
    degrees: f64,
    handle: Handle,
    (x, y): (f64, f64),
    centered: bool,
    keep: bool,
) -> Rect {
    let (hx, hy) = (f64::from(handle.0), f64::from(handle.1));
    let (cx, cy) = middle(r);
    // From the point that stays to the pointer, unturned.
    let stays = if centered {
        (0.0, 0.0)
    } else {
        (-hx * r.w / 2.0, -hy * r.h / 2.0)
    };
    let at = local(r, degrees, x, y);
    let reach = (at.0 - stays.0, at.1 - stays.1);
    let whole = if centered { 2.0 } else { 1.0 };
    let (w, h) = if keep && handle.0 != 0 && handle.1 != 0 {
        // As far along the diagonal as the pointer is.
        let d = (hx * r.w, hy * r.h);
        let share = whole * (reach.0 * d.0 + reach.1 * d.1) / (d.0 * d.0 + d.1 * d.1).max(1e-9);
        let least = MIN_SIDE / r.w.min(r.h).max(1e-9);
        let share = share.max(least.min(1.0));
        (r.w * share, r.h * share)
    } else {
        let side = |dir: f64, reach: f64, was: f64| {
            if dir == 0.0 {
                was
            } else {
                (whole * dir * reach).max(MIN_SIDE)
            }
        };
        (side(hx, reach.0, r.w), side(hy, reach.1, r.h))
    };
    // The new middle, from what stays.
    let to = if centered {
        (0.0, 0.0)
    } else {
        (stays.0 + hx * w / 2.0, stays.1 + hy * h / 2.0)
    };
    let (dx, dy) = turned(to, degrees);
    Rect::new(cx + dx - w / 2.0, cy + dy - h / 2.0, w, h)
}

/// `r` with the same stretch another picture got by the same handle.
pub fn stretched(r: &Rect, degrees: f64, handle: Handle, share: (f64, f64)) -> Rect {
    let (hx, hy) = (f64::from(handle.0), f64::from(handle.1));
    let (w, h) = ((r.w * share.0).max(MIN_SIDE), (r.h * share.1).max(MIN_SIDE));
    let (cx, cy) = middle(r);
    let (dx, dy) = turned((hx * (w - r.w) / 2.0, hy * (h - r.h) / 2.0), degrees);
    Rect::new(cx + dx - w / 2.0, cy + dy - h / 2.0, w, h)
}

/// Opens `turn` around the middle of `r`; how many [`Item::PopClip`]s close
/// it.
fn push_turn(items: &mut Vec<Item>, r: &Rect, turn: &Turn) -> usize {
    let (x, y) = middle(r);
    let mut open = 0;
    if turn.degrees != 0.0 {
        items.push(Item::PushRotate {
            x,
            y,
            degrees: -turn.degrees,
        });
        open += 1;
    }
    if turn.flip_h || turn.flip_v {
        items.push(Item::PushFlip {
            x,
            y,
            h: turn.flip_h,
            v: turn.flip_v,
        });
        open += 1;
    }
    open
}

fn pop(items: &mut Vec<Item>, count: usize) {
    items.extend((0..count).map(|_| Item::PopClip));
}

/// Draws the pictures of a pane that covers `area` of the view and shows
/// the sheet moved by `by`; then the selected ones' outlines and handles,
/// over them all. `hair` and `unit` are the view's
/// ([`crate::Viewport::hair`]).
pub(crate) fn draw(
    items: &mut Vec<Item>,
    pictures: &[PictureView],
    area: &Rect,
    by: (f64, f64),
    (hair, unit): (f64, f64),
) {
    let radius = HANDLE_RADIUS * unit;
    let moved = |r: &Rect| Rect::new(r.x + by.0, r.y + by.1, r.w, r.h);
    let reach = Rect::new(
        area.x - 2.0 * radius,
        area.y - 2.0 * radius,
        area.w + 4.0 * radius,
        area.h + 4.0 * radius,
    );
    let here = |p: &&PictureView| {
        turned_bounds(&moved(&p.rect), p.turn.degrees)
            .intersect(&reach)
            .is_some()
    };
    for p in pictures.iter().filter(here) {
        let open = push_turn(items, &moved(&p.rect), &p.turn);
        for piece in &p.pieces {
            let rect = moved(&piece.rect);
            let inner = if piece.turn.is_none() {
                0
            } else {
                push_turn(items, &rect, &piece.turn)
            };
            if piece.missing {
                draw_missing(items, rect);
            }
            items.extend(piece.images.iter().map(|uri| Item::Image {
                uri: uri.clone(),
                rect,
            }));
            pop(items, inner);
        }
        if let Some(chart) = &p.chart {
            let r = moved(&p.rect);
            items.push(Item::Group {
                x: r.x,
                y: r.y,
                sx: r.w / chart.size.0.max(1e-9),
                sy: r.h / chart.size.1.max(1e-9),
                items: chart.items.clone(),
            });
        }
        pop(items, open);
    }
    for p in pictures.iter().filter(|p| p.selected).filter(here) {
        let r = moved(&p.rect);
        // Mirroring changes neither the outline nor the handles.
        let turn = Turn {
            degrees: p.turn.degrees,
            ..Turn::default()
        };
        let open = push_turn(items, &r, &turn);
        items.push(Item::Outline {
            rect: Rect::new(r.x - hair / 2.0, r.y - hair / 2.0, r.w + hair, r.h + hair),
            role: Role::PictureFrame,
            width: hair,
        });
        items.extend(handles(&r, unit).map(|(hx, hy)| Item::Handle {
            x: r.x + r.w * (f64::from(hx) + 1.0) / 2.0,
            y: r.y + r.h * (f64::from(hy) + 1.0) / 2.0,
            radius,
        }));
        pop(items, open);
    }
}

/// A crossed frame where an image can't be shown.
fn draw_missing(items: &mut Vec<Item>, r: Rect) {
    items.push(Item::Fill {
        rect: r,
        role: Role::Header,
    });
    items.push(Item::Lines {
        role: Role::ButtonFrame,
        width: 1.0,
        segments: vec![
            [r.x, r.y, r.right(), r.bottom()],
            [r.right(), r.y, r.x, r.bottom()],
        ],
    });
    items.push(Item::Outline {
        rect: r,
        role: Role::ButtonFrame,
        width: 1.0,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: Rect = Rect {
        x: 100.0,
        y: 50.0,
        w: 80.0,
        h: 40.0,
    };

    fn near(a: Rect, b: Rect) {
        let far = [a.x - b.x, a.y - b.y, a.w - b.w, a.h - b.h];
        assert!(far.iter().all(|d| d.abs() < 1e-6), "{a:?} != {b:?}");
    }

    #[test]
    fn turned_pictures_are_hit_where_they_show() {
        assert!(is_on(&R, 0.0, 101.0, 51.0));
        // On its side it reaches 40 up and down from its middle (140, 70).
        assert!(!is_on(&R, 90.0, 101.0, 51.0));
        assert!(is_on(&R, 90.0, 140.0, 32.0));
        near(turned_bounds(&R, 90.0), Rect::new(120.0, 30.0, 40.0, 80.0));
    }

    #[test]
    fn handles_are_where_the_turn_puts_them() {
        assert_eq!(handle_at(&R, 0.0, 182.0, 88.0, 1.0), Some((1, 1)));
        assert_eq!(handle_at(&R, 0.0, 140.0, 48.0, 1.0), Some((0, -1)));
        assert_eq!(handle_at(&R, 0.0, 140.0, 70.0, 1.0), None);
        // Turned a quarter clockwise the top left corner is at the top right.
        assert_eq!(handle_at(&R, 90.0, 160.0, 30.0, 1.0), Some((-1, -1)));
        // No room for the middle ones.
        let small = Rect::new(0.0, 0.0, 16.0, 16.0);
        assert_eq!(handle_at(&small, 0.0, 8.0, 0.0, 1.0), None);
        assert_eq!(handle_at(&small, 0.0, 15.0, 1.0, 1.0), Some((1, -1)));
        assert_eq!(handle_direction((1, 0), 0.0), 0);
        assert_eq!(handle_direction((1, 1), 0.0), 1);
        assert_eq!(handle_direction((0, -1), 0.0), 2);
        assert_eq!(handle_direction((1, -1), 0.0), 3);
        assert_eq!(handle_direction((1, 0), 90.0), 2);
    }

    #[test]
    fn corners_keep_the_proportions_and_sides_stretch() {
        // Twice as far along the diagonal.
        near(
            resized(&R, 0.0, (1, 1), (260.0, 130.0), false, true),
            Rect::new(100.0, 50.0, 160.0, 80.0),
        );
        // The top left corner: the bottom right stays.
        near(
            resized(&R, 0.0, (-1, -1), (140.0, 70.0), false, true),
            Rect::new(140.0, 70.0, 40.0, 20.0),
        );
        near(
            resized(&R, 0.0, (1, 0), (200.0, 0.0), false, true),
            Rect::new(100.0, 50.0, 100.0, 40.0),
        );
        near(
            resized(&R, 0.0, (0, 1), (0.0, 100.0), true, true),
            Rect::new(100.0, 40.0, 80.0, 60.0),
        );
        // A chart's corner goes where the pointer does.
        near(
            resized(&R, 0.0, (1, 1), (260.0, 70.0), false, false),
            Rect::new(100.0, 50.0, 160.0, 20.0),
        );
        // Past the side that stays: as small as it gets, never turned over.
        let r = resized(&R, 0.0, (1, 0), (0.0, 0.0), false, true);
        assert_eq!((r.x, r.w), (100.0, 1.0));
        let r = resized(&R, 0.0, (1, 1), (0.0, 0.0), false, true);
        assert!(r.w >= 1.0 && r.h >= 1.0 - 1e-9 && (r.w / r.h - 2.0).abs() < 1e-9);
    }

    #[test]
    fn a_turned_picture_keeps_its_far_side_in_place() {
        // On its side, its right edge is at the bottom: y = 110.
        let r = resized(&R, 90.0, (1, 0), (140.0, 130.0), false, true);
        assert!((r.w - 100.0).abs() < 1e-6 && (r.h - 40.0).abs() < 1e-6);
        let b = turned_bounds(&r, 90.0);
        near(b, Rect::new(120.0, 30.0, 40.0, 100.0));
        // Another one stretched as much by the same handle.
        near(stretched(&R, 90.0, (1, 0), (1.25, 1.0)), r);
    }

    fn view(selected: bool, degrees: f64) -> PictureView {
        PictureView {
            rect: R,
            turn: Turn {
                degrees,
                flip_h: degrees != 0.0,
                flip_v: false,
            },
            pieces: vec![PieceView {
                rect: R,
                turn: Turn::default(),
                images: vec!["a".into()],
                missing: false,
            }],
            chart: None,
            selected,
        }
    }

    #[test]
    fn draws_what_the_pane_shows() {
        let area = Rect::new(40.0, 20.0, 400.0, 300.0);
        let mut items = Vec::new();
        draw(
            &mut items,
            &[view(false, 0.0)],
            &area,
            (10.0, -5.0),
            (1.0, 1.0),
        );
        assert_eq!(
            items,
            vec![Item::Image {
                uri: "a".into(),
                rect: Rect::new(110.0, 45.0, 80.0, 40.0)
            }]
        );
        items.clear();
        draw(
            &mut items,
            &[view(true, 0.0)],
            &area,
            (-900.0, 0.0),
            (1.0, 1.0),
        );
        assert!(items.is_empty(), "scrolled away");
        // Turned and mirrored, and every turn is closed again.
        draw(
            &mut items,
            &[view(true, 30.0)],
            &area,
            (0.0, 0.0),
            (1.0, 1.0),
        );
        let open = |i: &&Item| matches!(i, Item::PushRotate { .. } | Item::PushFlip { .. });
        assert_eq!(items.iter().filter(open).count(), 3);
        assert_eq!(items.iter().filter(|i| **i == Item::PopClip).count(), 3);
        let handles = |i: &&Item| matches!(i, Item::Handle { .. });
        assert_eq!(items.iter().filter(handles).count(), 8);
    }
}
