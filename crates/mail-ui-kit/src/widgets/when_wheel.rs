//! `Wheel`: a column of rows that turns past a band, the row in the band chosen. It turns to a
//! scroll, a drag, a press on a row and the keyboard. What stands on a row is the caller's to say,
//! so a wheel may go round, go on, or end.
//!
//! Where it stands is a number of rows turned. A drag holds it anywhere; let go, it settles on the
//! nearest row. How a row looks as it nears the edge is the sheet's.

use crate::host::Host;
use crate::widgets::when_picker::css;
use dioxus::html::geometry::WheelDelta;
use dioxus::html::input_data::MouseButton;
use dioxus::prelude::*;
use ui_components::host::captured::{CapturedPointer, PointerPhase};
use ui_components::host::pointer_capture::use_pointer_capture;
use ui_components::host::signals::HostSignals;
use ui_components::prelude::Scale;

/// A row's height in the sheet, in pixels: what a drag or a scroll of that far turns by one.
const ROW: f64 = 28.0;
/// How many rows are drawn either side of the band: those seen, and one more to turn in.
const EACH_SIDE: i64 = 3;
/// How many rows Page Up and Page Down turn: a week of days.
const PAGE: i64 = 7;

/// The row nearest `turned`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a wheel is never turned past what an i64 counts, and a cast stops at its ends"
)]
fn nearest(turned: f64) -> i64 {
    turned.round() as i64
}

#[expect(
    clippy::cast_precision_loss,
    reason = "rows are counted in tens, far inside what an f64 holds"
)]
fn rows(row: i64) -> f64 {
    row as f64
}

/// How many rows a scroll goes back by: one for each notch of a mouse's wheel, and as far as the
/// fingers go on a touchpad, which counts the screen's own pixels.
fn scrolled(delta: WheelDelta, scale: Scale) -> f64 {
    match delta {
        WheelDelta::Lines(by) => by.y,
        WheelDelta::Pixels(by) => by.y * f64::from(Scale::DENOMINATOR) / (ROW * f64::from(scale.0)),
        WheelDelta::Pages(_) => 0.0,
    }
}

/// The furthest row from `from` towards `to` that `says` has: a wheel stops at its last.
fn reach(from: i64, to: i64, says: impl Fn(i64) -> bool) -> i64 {
    let step = (to - from).signum();
    let mut at = from;
    while at != to && says(at + step) {
        at += step;
    }
    at
}

/// The wheel, standing on `row` when it first shows. `says` names a row, `None` past an end;
/// `onpick` hears each row that comes to the band.
#[component]
pub fn Wheel(
    /// Which wheel of those side by side, for Left and Right.
    place: usize,
    label: String,
    row: i64,
    /// How many rows its caller goes round after, where that can change: then the wheel stands on
    /// `row` anew.
    #[props(default)]
    round: i64,
    /// Whether it holds words rather than a number.
    #[props(default)]
    wide: bool,
    says: Callback<i64, Option<String>>,
    onpick: EventHandler<i64>,
) -> Element {
    let mut turned = use_signal(|| rows(row));
    let mut of = use_signal(|| round);
    use_effect(use_reactive!(|round, row| {
        if *of.peek() != round {
            of.set(round);
            turned.set(rows(row));
        }
    }));
    // Where a drag took hold: the pointer, and how far the wheel was turned.
    let mut grip = use_signal(|| None::<(f64, f64)>);
    let mut dragged = use_signal(|| false);
    // What a scroll has moved short of a whole row.
    let mut over = use_signal(|| 0.0_f64);
    let stand = use_callback(move |to: f64| {
        let before = nearest(*turned.peek());
        let now = nearest(to);
        let end = reach(before, now, |row| says.call(row).is_some());
        // Held past its last row it stays there, rather than half a row beyond.
        let beyond = to - rows(end);
        let ends = says.call(end + if beyond < 0.0 { -1 } else { 1 }).is_none();
        turned.set(if end == now && !(ends && beyond != 0.0) {
            to
        } else {
            rows(end)
        });
        if end != before {
            onpick.call(end);
        }
    });
    let mut pull = move |y: f64| {
        let held = *grip.peek();
        if let Some((from, stood)) = held {
            if (y - from).abs() > 3.0 {
                dragged.set(true);
            }
            stand.call(stood - (y - from) / ROW);
        }
    };
    let mut let_go = move || {
        if grip.write().take().is_some() {
            let to = *turned.peek();
            stand.call(to.round());
        }
    };
    let host = use_hook(try_consume_context::<HostSignals>);
    let hold = use_pointer_capture(move |pointer: CapturedPointer| match pointer.phase {
        PointerPhase::Drag => pull(f64::from(pointer.at.y.0)),
        PointerPhase::Release => let_go(),
        PointerPhase::Press => {}
    });
    let at = turned();
    let middle = nearest(at);
    rsx! {
        div {
            class: css::when_wheel,
            role: "spinbutton",
            tabindex: "0",
            aria_label: label,
            aria_valuenow: "{middle}",
            aria_valuetext: says.call(middle),
            "data-wheel": "{place}",
            "data-wide": wide.then_some("true"),
            "data-held": grip().is_some().then_some("true"),
            onmounted: move |event| hold.on_mounted(event),
            onpointerdown: move |event: PointerEvent| {
                if event.trigger_button() != Some(MouseButton::Primary) {
                    return;
                }
                dragged.set(false);
                let stood = *turned.peek();
                grip.set(Some((event.client_coordinates().y, stood)));
                // Held or not, the moves over the wheel itself are heard below.
                let _held = hold.begin();
            },
            onpointermove: move |event: PointerEvent| pull(event.client_coordinates().y),
            onpointerup: move |_| let_go(),
            onwheel: move |event: WheelEvent| {
                event.stop_propagation();
                event.prevent_default();
                let scale = host.map_or(Scale::ONE, |host| *host.scale.peek());
                let moved = *over.peek() - scrolled(event.delta(), scale);
                over.set(moved.fract());
                let to = *turned.peek() + moved.trunc();
                stand.call(to);
            },
            onkeydown: move |event: KeyboardEvent| {
                let by = match event.key().to_string().as_str() {
                    "ArrowUp" => -1,
                    "ArrowDown" => 1,
                    "PageUp" => -PAGE,
                    "PageDown" => PAGE,
                    side @ ("ArrowLeft" | "ArrowRight") => {
                        event.prevent_default();
                        event.stop_propagation();
                        let beside = if side == "ArrowLeft" { place.checked_sub(1) } else { place.checked_add(1) };
                        if let Some(beside) = beside {
                            Host::focus_built(format!("[data-wheel=\"{beside}\"]"));
                        }
                        return;
                    }
                    _ => return,
                };
                event.prevent_default();
                event.stop_propagation();
                let to = *turned.peek() + rows(by);
                stand.call(to);
            },
            for row in middle - EACH_SIDE..=middle + EACH_SIDE {
                span {
                    key: "{row}",
                    class: css::when_notch,
                    aria_hidden: "true",
                    "data-far": "{(row - middle).abs()}",
                    style: "--at:{rows(row) - at}",
                    onclick: move |_| {
                        if !*dragged.peek() {
                            stand.call(rows(row));
                        }
                    },
                    {says.call(row)}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ROW, reach, scrolled};
    use dioxus::html::geometry::WheelDelta;
    use ui_components::prelude::Scale;

    #[test]
    fn a_notch_is_a_row_and_a_touchpad_goes_as_far_on_any_screen() {
        let twice = Scale::from_percent(200);
        for (delta, scale, want) in [
            (WheelDelta::lines(0.0, 1.0, 0.0), Scale::ONE, 1.0),
            (WheelDelta::lines(0.0, -1.0, 0.0), twice, -1.0),
            (WheelDelta::pixels(0.0, ROW, 0.0), Scale::ONE, 1.0),
            (WheelDelta::pixels(0.0, 2.0 * ROW, 0.0), twice, 1.0),
        ] {
            let got = scrolled(delta, scale);
            assert!((got - want).abs() < 1e-9, "{delta:?} at {scale:?}: {got}");
        }
    }

    #[test]
    fn a_wheel_stops_at_its_last_row() {
        let to_come = |row| row >= 0;
        assert_eq!(reach(3, 5, to_come), 5);
        assert_eq!(reach(3, -4, to_come), 0);
        assert_eq!(reach(0, -1, to_come), 0);
    }
}
