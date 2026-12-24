//! The editor's hue x chroma field with its draggable handles: pointer down picks the handle
//! under it (or keeps the active one) and moves it, a drag follows, arrow keys nudge
//!.

use super::super::css;
use super::{edit, field};
use dioxus::prelude::*;
use edit::Nudge;
use std::rc::Rc;
use ui_components::base::geometry::units::{Point, Px, Rect};
use ui_components::base::vocab::Check;
use ui_components::host::measure::client_rect;
use ui_components::host::narrow;
use ui_components::motion::drag::{DragPhase, use_drag};
use ui_components::style::appearance::theme::Scheme;
use ui_components::style::space::dot_paint::DotPaint;
use ui_components::style::space::{look::SpaceLook, palette::derive};

/// A handle's reach: pointer down within its radius picks it.
const HANDLE_RADIUS: f32 = 11.0;

/// The field follows the pointer from the first pixel.
const NO_THRESHOLD: Px = Px(0.0);

/// The handle under `at` on a field occupying `rect`, if any.
fn handle_under(look: &SpaceLook, rect: Rect, at: Point) -> Option<usize> {
    look.dots.iter().position(|dot| {
        let (x, y) = field::place(*dot);
        let cx = rect.left().0 + narrow::f32_of(x) * rect.size.width.0;
        let cy = rect.top().0 + narrow::f32_of(y) * rect.size.height.0;
        (at.x.0 - cx).hypot(at.y.0 - cy) <= HANDLE_RADIUS
    })
}

/// The pointer's place on the field as fractions across and down.
fn fractions(rect: Rect, at: Point) -> (f64, f64) {
    let share = |offset: f32, length: f32| {
        if length > 0.0 {
            f64::from(offset / length)
        } else {
            0.0
        }
    };
    (
        share(at.x.0 - rect.left().0, rect.size.width.0),
        share(at.y.0 - rect.top().0, rect.size.height.0),
    )
}

/// A dioxus client point as a layout point.
fn point(at: dioxus::html::geometry::ClientPoint) -> Point {
    Point {
        x: Px(narrow::f32_of(at.x)),
        y: Px(narrow::f32_of(at.y)),
    }
}

/// A percentage for an inline `left` or `top`.
fn percent(share: f64) -> String {
    format!("{:.2}%", share * 100.0)
}

/// The hue x chroma plane and its handles.
#[component]
pub(super) fn Field(
    look: SpaceLook,
    scheme: Scheme,
    current: usize,
    onpick: EventHandler<usize>,
    onchange: EventHandler<SpaceLook>,
) -> Element {
    let drag = use_drag::<usize>(NO_THRESHOLD);
    let mut element = use_signal(|| None::<Rc<MountedData>>);
    let mut bounds = use_signal(|| None::<Rect>);
    let palette = derive(&look.dots, scheme);
    let plane = field::plane(scheme);
    let look_down = look.clone();
    let look_move = look.clone();
    rsx! {
        div {
            class: css::ds_field,
            onmounted: move |event| element.set(Some(event.data())),
            onpointerdown: move |event| {
                let at = point(event.client_coordinates());
                let look = look_down.clone();
                let Some(mounted) = element() else { return };
                spawn(async move {
                    let Some(rect) = client_rect(&mounted).await else { return };
                    bounds.set(Some(rect));
                    let index = handle_under(&look, rect, at).unwrap_or(current);
                    onpick.call(index);
                    drag.down(index, at);
                    let (x, y) = fractions(rect, at);
                    onchange.call(edit::moved(&look, index, field::dot_at(x, y)));
                });
            },
            onpointermove: move |event| {
                let (DragPhase::Pending { key, .. } | DragPhase::Live { key, .. }) = drag.phase() else {
                    return;
                };
                let at = point(event.client_coordinates());
                drag.moved(at);
                if let Some(rect) = bounds() {
                    let (x, y) = fractions(rect, at);
                    onchange.call(edit::moved(&look_move, key, field::dot_at(x, y)));
                }
            },
            onpointerup: move |_| {
                let _ended = drag.up(); // Nothing here takes a drop: the pointer-up only ends the drag.
            },
            div { class: css::ds_field_plane, style: "background-image:url({plane.colours})" }
            div { class: css::ds_field_dots, style: "background-image:url({plane.dots})" }
            for (index, dot) in look.dots.iter().copied().enumerate() {
                Handle {
                    key: "{index}",
                    index,
                    left: percent(field::place(dot).0),
                    top: percent(field::place(dot).1),
                    fill: palette.picked.get(index).cloned().unwrap_or_default(),
                    text: format!("{}°, {}%", dot.hue.round(), (dot.chroma * 100.0).round()),
                    on: if index == current { Check::On } else { Check::Off },
                    onkey: {
                        let look = look.clone();
                        move |nudge: Nudge| {
                            onpick.call(index);
                            onchange.call(edit::nudged(&look, index, nudge));
                        }
                    },
                }
            }
        }
    }
}

/// One draggable dot: a slider over hue and chroma, moved by arrow keys.
#[component]
fn Handle(
    index: usize,
    left: String,
    top: String,
    fill: String,
    text: String,
    on: Check,
    onkey: EventHandler<Nudge>,
) -> Element {
    rsx! {
        div {
            class: css::ds_handle,
            role: "slider",
            tabindex: "0",
            "aria-label": mail_ui_model::copy::aria::space_colour(index + 1),
            "aria-valuetext": "{text}",
            "aria-pressed": on.aria(),
            style: "left:{left};top:{top};{DotPaint::solid(&fill).style_attr()}",
            onkeydown: move |event| {
                if let Some(nudge) = Nudge::of(&event.key()) {
                    event.prevent_default();
                    onkey.call(nudge);
                }
            },
        }
    }
}
