//! Where the ribbon's buttons go in a window of some width. The ribbon
//! never wraps: as the window narrows, labels go first, then groups fold
//! into ▾ buttons (Editing and Cells before the others), rarely used
//! buttons move to the ⋯ at the end, and last whole groups do. Plain
//! arithmetic, so menus and key tips know where every button is.

use crate::ribbon::spec::{Control, Group, Kind};

/// A button's side, and the width its ▾ adds.
pub const BUTTON: f32 = 24.0;
pub const ARROW: f32 = 11.0;
/// One spacing scale, on a 4 px grid: buttons 2 apart, 8 from a group's
/// edge, so 16 between two groups' buttons. Space between groups is
/// always more than space inside them, so the eye sees where one ends.
/// Groups meet edge to edge, and a thin line, as Excel's, marks where.
pub const BUTTON_GAP: f32 = 2.0;
/// From a group's edge (its line) to its first and last button.
pub const GROUP_PAD: f32 = 8.0;
/// A folded group's button.
const FOLDED: f32 = BUTTON + ARROW;
/// Space before the first group and after the last.
pub const EDGE: f32 = 4.0;
/// A group's name keeps this much from its sides.
const NAME_PAD: f32 = 4.0;

/// The width of `text` in the ribbon's 12 px font, near enough to lay it
/// out (a test keeps it honest by letters, the labels are ours).
pub fn text_width(text: &str) -> f32 {
    text.chars()
        .map(|c| match c {
            'i' | 'l' | 'j' | 't' | 'f' | 'r' | 'I' | ' ' | '.' | '\'' => 4.0,
            'm' | 'w' | 'M' | 'W' | '&' | '@' => 10.4,
            c if c.is_ascii_uppercase() => 7.8,
            _ => 6.8,
        })
        .sum()
}

/// How wide `control` is with (or without) its label.
pub fn control_width(control: &Control, label: bool) -> f32 {
    let icon = match control.kind {
        Kind::Button(_) => BUTTON,
        Kind::Split(..) | Kind::Drop(_) => BUTTON + ARROW,
        Kind::Combo(_, width) => return width,
    };
    if label {
        icon + text_width(control.label) + 4.0
    } else {
        icon
    }
}

/// A button on the ribbon: its place among the tab's groups and its frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slot {
    pub group: usize,
    pub control: usize,
    pub x: f32,
    pub width: f32,
    pub label: bool,
}

/// A group on the ribbon.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroupSlot {
    pub group: usize,
    pub x: f32,
    pub width: f32,
    /// Only its ▾ button shows.
    pub folded: bool,
}

/// A tab laid out.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Layout {
    pub groups: Vec<GroupSlot>,
    pub slots: Vec<Slot>,
    /// The ⋯ button's place, if anything is behind it: the rare buttons of
    /// shown groups, and whole groups.
    pub overflow_x: Option<f32>,
    pub overflow: Vec<(usize, Vec<usize>)>,
}

/// How far the groups are reduced.
#[derive(Debug, Clone, PartialEq)]
struct Reduced {
    labels: Vec<bool>,
    folded: Vec<bool>,
    gone: Vec<bool>,
    rare_hidden: bool,
}

/// One more reduction.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    DropLabels(usize),
    Fold(usize),
    HideRare,
    Remove(usize),
}

fn steps(groups: &[Group]) -> Vec<Step> {
    let mut steps: Vec<Step> = (0..groups.len())
        .rev()
        .filter(|&g| groups[g].controls.iter().any(|c| c.labelled))
        .map(Step::DropLabels)
        .collect();
    let mut folds: Vec<usize> = (0..groups.len()).filter(|&g| groups[g].folds > 0).collect();
    folds.sort_by_key(|&g| groups[g].folds);
    let first = folds.len().min(2);
    steps.extend(folds[..first].iter().map(|&g| Step::Fold(g)));
    if groups.iter().any(|g| g.controls.iter().any(|c| c.rare)) {
        steps.push(Step::HideRare);
    }
    steps.extend(folds[first..].iter().map(|&g| Step::Fold(g)));
    steps.extend((0..groups.len()).rev().map(Step::Remove));
    steps
}

fn shows(reduced: &Reduced, group: usize, control: &Control) -> bool {
    !reduced.gone[group] && !reduced.folded[group] && !(reduced.rare_hidden && control.rare)
}

/// Places the groups as far as they are `reduced`; the second result is
/// the width they take.
fn place(groups: &[Group], reduced: &Reduced) -> (Layout, f32) {
    let mut layout = Layout::default();
    // Where the next group starts.
    let mut x = EDGE;
    for (g, group) in groups.iter().enumerate() {
        if reduced.gone[g] {
            layout
                .overflow
                .push((g, (0..group.controls.len()).collect()));
            continue;
        }
        let start = x;
        let mut content = start + GROUP_PAD;
        if reduced.folded[g] {
            content += FOLDED;
        } else {
            let mut behind = Vec::new();
            let mut first = true;
            for (c, control) in group.controls.iter().enumerate() {
                if !shows(reduced, g, control) {
                    behind.push(c);
                    continue;
                }
                if !first {
                    content += BUTTON_GAP;
                }
                first = false;
                let label = control.labelled && reduced.labels[g];
                let width = control_width(control, label);
                layout.slots.push(Slot {
                    group: g,
                    control: c,
                    x: content,
                    width,
                    label,
                });
                content += width;
            }
            if !behind.is_empty() {
                layout.overflow.push((g, behind));
            }
        }
        // Its name fits under it (10 px text, a little narrower than 12).
        let name = text_width(group.name) * 0.86 + 2.0 * NAME_PAD;
        let width = (content + GROUP_PAD - start).max(name);
        layout.groups.push(GroupSlot {
            group: g,
            x: start,
            width,
            folded: reduced.folded[g],
        });
        x = start + width;
    }
    // The last group's right edge.
    let mut end = layout.groups.last().map_or(EDGE, |g| g.x + g.width);
    if !layout.overflow.is_empty() {
        let at = if layout.groups.is_empty() {
            EDGE
        } else {
            end + GROUP_PAD
        };
        layout.overflow_x = Some(at);
        end = at + BUTTON;
    }
    (layout, end + EDGE)
}

/// The tab's `groups` in a window `width` points wide.
pub fn lay_out(groups: &[Group], width: f32) -> Layout {
    let n = groups.len();
    let mut reduced = Reduced {
        labels: vec![true; n],
        folded: vec![false; n],
        gone: vec![false; n],
        rare_hidden: false,
    };
    let (mut layout, mut needs) = place(groups, &reduced);
    for step in steps(groups) {
        if needs <= width {
            break;
        }
        match step {
            Step::DropLabels(g) => reduced.labels[g] = false,
            Step::Fold(g) => reduced.folded[g] = true,
            Step::HideRare => reduced.rare_hidden = true,
            Step::Remove(g) => reduced.gone[g] = true,
        }
        (layout, needs) = place(groups, &reduced);
    }
    layout
}

impl Layout {
    /// Where a control is shown: its own place, its folded group's button
    /// or the ⋯ button (left edge and width).
    pub fn place_of(&self, group: usize, control: usize) -> Option<(f32, f32)> {
        if let Some(s) = self
            .slots
            .iter()
            .find(|s| s.group == group && s.control == control)
        {
            return Some((s.x, s.width));
        }
        self.group_button(group)
            .or_else(|| self.overflow_x.map(|x| (x, BUTTON)))
    }

    /// The ▾ button of a folded group.
    pub fn group_button(&self, group: usize) -> Option<(f32, f32)> {
        self.groups
            .iter()
            .find(|g| g.group == group && g.folded)
            .map(|g| (g.x + GROUP_PAD, FOLDED))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ribbon::spec::TabId;

    fn home(width: f32) -> Layout {
        lay_out(TabId::Home.groups(), width)
    }

    fn folded(layout: &Layout) -> Vec<&'static str> {
        layout
            .groups
            .iter()
            .filter(|g| g.folded)
            .map(|g| TabId::Home.groups()[g.group].name)
            .collect()
    }

    fn ends(layout: &Layout) -> f32 {
        layout
            .overflow_x
            .map(|x| x + BUTTON)
            .into_iter()
            .chain(layout.groups.iter().map(|g| g.x + g.width))
            .fold(0.0, f32::max)
    }

    #[test]
    fn never_wider_than_the_window_and_nothing_is_lost() {
        for (tab, name, _) in TabId::every() {
            let groups = tab.groups();
            for width in (120..2600).step_by(7) {
                let width = width as f32;
                let layout = lay_out(groups, width);
                assert!(ends(&layout) + EDGE <= width, "{name} at {width}");
                for (g, group) in groups.iter().enumerate() {
                    for c in 0..group.controls.len() {
                        assert!(layout.place_of(g, c).is_some(), "{name} at {width}: {c}");
                    }
                }
                // Left to right, none over another.
                for pair in layout.slots.windows(2) {
                    assert!(pair[0].x + pair[0].width <= pair[1].x + 0.01);
                }
            }
        }
    }

    #[test]
    fn one_spacing_scale_and_more_space_between_groups_than_inside() {
        for (tab, name, _) in TabId::every() {
            let layout = lay_out(tab.groups(), 2600.0);
            for pair in layout.slots.windows(2) {
                let space = pair[1].x - (pair[0].x + pair[0].width);
                if pair[0].group == pair[1].group {
                    assert!((space - BUTTON_GAP).abs() < 0.01, "{name}");
                } else {
                    assert!(space >= 2.0 * GROUP_PAD - 0.01, "{name}");
                }
            }
            for g in &layout.groups {
                let inside: Vec<&Slot> =
                    layout.slots.iter().filter(|s| s.group == g.group).collect();
                if let Some(first) = inside.first() {
                    assert!((first.x - g.x - GROUP_PAD).abs() < 0.01, "{name}");
                }
                if let Some(last) = inside.last() {
                    assert!(g.x + g.width - (last.x + last.width) >= GROUP_PAD - 0.01);
                }
            }
            // Groups meet where their line is drawn.
            for pair in layout.groups.windows(2) {
                assert!(
                    (pair[1].x - (pair[0].x + pair[0].width)).abs() < 0.01,
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn a_wide_window_shows_everything() {
        let wide = home(2400.0);
        assert!(folded(&wide).is_empty() && wide.overflow.is_empty());
        assert!(wide.slots.iter().any(|s| s.label));
    }

    #[test]
    fn narrowing_drops_labels_then_folds_editing_cells_and_the_rest() {
        let mut order: Vec<String> = Vec::new();
        for width in (100..2600).rev() {
            let layout = home(width as f32);
            for name in folded(&layout) {
                if !order.iter().any(|n| n == name) {
                    order.push(name.to_owned());
                }
            }
            if !layout.overflow.is_empty() && !order.iter().any(|n| n == "⋯") {
                order.push("⋯".to_owned());
            }
            if !folded(&layout).is_empty() {
                assert!(layout.slots.iter().all(|s| !s.label));
            }
        }
        assert_eq!(
            order,
            [
                "Editing",
                "Cells",
                "⋯",
                "Number",
                "Alignment",
                "Font",
                "Clipboard"
            ]
        );
    }

    #[test]
    fn the_default_window_keeps_clipboard_font_and_alignment_open() {
        // With the 2/8/16 spacing the 1200 px window also folds Number (it
        // stays open from 1264 px): the owner took that for the airier look.
        let layout = home(1184.0);
        let folded = folded(&layout);
        assert!(
            folded.len() <= 3
                && !folded
                    .iter()
                    .any(|g| ["Clipboard", "Font", "Alignment"].contains(g)),
            "{folded:?} and {} behind ⋯",
            layout.overflow.len()
        );
    }

    #[test]
    fn wide_windows_fold_nothing() {
        // A maximized 1920 px window folds nothing of Home (Cells and
        // Editing show icons without labels: every label needs 2212 px).
        let layout = home(1904.0);
        assert!(folded(&layout).is_empty() && layout.overflow.is_empty());
    }
}
