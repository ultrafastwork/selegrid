//! The status bar's zoom: -, a slider, + and the percentage, as Excel has
//! them. The slider's middle is 100%: 10% is at its left end, 400% at its
//! right.

use fs_calc::view::ZOOM_RANGE;
use nsh_base::theme;
use nsh_core::element::desktop::MenuItem;
use nsh_core::prelude::*;

use crate::editing::Input;
use crate::grid::Grid;
use crate::ribbon::icons::Icon;
use crate::ribbon::view::{glyph, hover};
use crate::view::ViewAction;

/// The slider's length, and its thumb's width.
const TRACK: f32 = 110.0;
const THUMB: f32 = 6.0;

/// How near its middle the slider means 100%.
const CATCH: f64 = 0.03;

/// Where `zoom` is on the slider, 0 to 1.
fn place_of(zoom: u32) -> f64 {
    let (least, most) = (f64::from(ZOOM_RANGE.0), f64::from(ZOOM_RANGE.1));
    let z = f64::from(zoom).clamp(least, most);
    if z <= 100.0 {
        (z - least) / (100.0 - least) / 2.0
    } else {
        0.5 + (z - 100.0) / (most - 100.0) / 2.0
    }
}

/// The zoom at `place`.
fn zoom_at(place: f64) -> u32 {
    let (least, most) = (f64::from(ZOOM_RANGE.0), f64::from(ZOOM_RANGE.1));
    let p = place.clamp(0.0, 1.0);
    let z = if (p - 0.5).abs() < CATCH {
        100.0
    } else if p < 0.5 {
        least + p * 2.0 * (100.0 - least)
    } else {
        100.0 + (p - 0.5) * 2.0 * (most - 100.0)
    };
    z.round() as u32
}

fn button(grid: Grid, icon: Icon, name: &'static str, up: bool) -> View {
    view()
        .label(name)
        .w(px(18.0))
        .h(px(16.0))
        .items_center()
        .justify_center()
        .rounded(px(3.0))
        .hover(|s| s.bg(hover()))
        .on_press(move || {
            grid.send(Input::View(ViewAction::ZoomStep(up)));
            grid.refocus();
        })
        .child(glyph(icon, 14.0))
}

pub fn zoom_bar(grid: Grid) -> impl IntoElement {
    let zoom = move || grid.ribbon.with(|s| s.zoom);
    let drag = move |x: f32| {
        let to = zoom_at(f64::from((x - THUMB / 2.0) / (TRACK - THUMB)));
        if grid.model.with(|m| m.sheet_view().zoom) != to {
            grid.send(Input::View(ViewAction::Zoom(to)));
        }
    };
    let slider = view()
        .label("Zoom")
        .relative()
        .w(px(TRACK))
        .h(px(16.0))
        .on_press_down(move |e: &PressEvent| drag(e.position.x.0))
        .on_mouse_move(move |e: &MouseEvent| {
            if e.pressed_button.is_some() {
                drag(e.position.x.0);
            }
        })
        .on_press_up(move |_: &PressEvent| grid.refocus())
        .on_pan_end(move |_: &PanEvent| grid.refocus())
        .child(
            view()
                .absolute()
                .left(px(0.0))
                .right(px(0.0))
                .top(px(7.5))
                .h(px(1.0))
                .bg(move || theme().muted_foreground),
        )
        .child(
            view()
                .absolute()
                .left(px(TRACK / 2.0 - 0.5))
                .top(px(5.0))
                .w(px(1.0))
                .h(px(6.0))
                .bg(move || theme().muted_foreground),
        )
        .child(
            view()
                .absolute()
                .left(move || px(place_of(zoom()) as f32 * (TRACK - THUMB)))
                .top(px(2.0))
                .w(px(THUMB))
                .h(px(12.0))
                .rounded(px(2.0))
                .bg(move || theme().foreground),
        );
    let percent = element_ref();
    let choices = move || {
        let now = grid.model.with(|m| m.sheet_view().zoom);
        let item = |p: u32| {
            MenuItem::new(format!("{p}%"))
                .checked(p == now)
                .on_select(move || {
                    grid.send(Input::View(ViewAction::Zoom(p)));
                    grid.refocus();
                })
        };
        let mut items: Vec<MenuItem> = [200, 150, 100, 75, 50, 25].into_iter().map(item).collect();
        items.push(MenuItem::separator());
        items.push(MenuItem::new("Fit Selection").on_select(move || {
            grid.send(Input::View(ViewAction::ZoomToSelection));
            grid.refocus();
        }));
        items
    };
    view()
        .flex_row()
        .flex_none()
        .items_center()
        .gap_1()
        .child(button(grid, Icon::Less, "Zoom Out", false))
        .child(slider)
        .child(button(grid, Icon::Add, "Zoom In", true))
        .child(
            view()
                .element_ref(&percent)
                .label("Zoom level")
                .w(px(40.0))
                .h(px(16.0))
                .items_center()
                .justify_center()
                .rounded(px(3.0))
                .hover(|s| s.bg(hover()))
                .on_press(move |e: &PressEvent| {
                    grid.show_menu_by(&percent, e, (0.0, -190.0), choices());
                })
                .child(text(move || SharedString::from(format!("{}%", zoom()))).text_xs()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slider_goes_there_and_back() {
        assert_eq!((zoom_at(0.0), zoom_at(0.5), zoom_at(1.0)), (10, 100, 400));
        assert_eq!(
            (place_of(10), place_of(100), place_of(400)),
            (0.0, 0.5, 1.0)
        );
        for zoom in [10, 25, 50, 90, 100, 125, 150, 200, 333, 400] {
            assert_eq!(zoom_at(place_of(zoom)), zoom);
        }
        // Near the middle it is 100%.
        assert_eq!((zoom_at(0.48), zoom_at(0.52)), (100, 100));
        assert_eq!((zoom_at(-1.0), zoom_at(7.0)), (10, 400));
    }
}
