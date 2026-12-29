//! `PinTiles`: the pinned grid.
//!
//! A group of `PinTile`s four to a row, the Add tile last, and a tile dragged onto another's place
//! takes it (the drop line shows where it lands). The grid never reorders itself: it hands the new
//! order to the caller, who owns it.

use super::pin_tile::css;
use crate::widgets::pin_tile::{PinFace, PinStatus, PinTile};
use dioxus::html::input_data::MouseButton;
use dioxus::prelude::*;
use std::rc::Rc;
use ui_components::base::geometry::units::{Point, Px};
use ui_components::base::press::{PointerButton, Press};
use ui_components::base::vocab::DropState;
use ui_components::components::content::provider_mark::MarkStyle;
use ui_components::components::lists::order::moved;
use ui_components::host::measure::client_rect;
use ui_components::host::narrow;
use ui_components::motion::drag::{DRAG_THRESHOLD, DragPhase, use_drag};
use ui_components::root::common::Common;

/// One pinned tile: its identity (an account's id), what it shows, its unread count and its
/// problem mark. Build it with [`PinItem::new`] and the setters, so a field added later does not
/// break the caller.
#[derive(Debug, Clone, PartialEq)]
pub struct PinItem<K> {
    /// The tile's identity, stable across renders; what `onpick` and `onreorder` speak in.
    pub key: K,
    /// What it shows.
    pub face: PinFace,
    /// The `Badge` on its corner; zero draws none.
    pub unread: u32,
    /// How its provider is drawn: the letter, or the favicon the app supplies for that account.
    pub mark: MarkStyle,
    /// The account's problem mark, in the tile's top-left corner ([`PinStatus::Quiet`] draws none).
    pub status: PinStatus,
}

impl<K> PinItem<K> {
    /// A tile for `key` showing `face`: no unread count, the letter mark, a quiet status.
    pub fn new(key: K, face: PinFace) -> Self {
        PinItem {
            key,
            face,
            unread: 0,
            mark: MarkStyle::Letter,
            status: PinStatus::Quiet,
        }
    }

    /// With this unread count (zero draws no badge).
    #[must_use]
    pub fn unread(self, unread: u32) -> Self {
        PinItem { unread, ..self }
    }

    /// With this provider mark.
    #[must_use]
    pub fn mark(self, mark: MarkStyle) -> Self {
        PinItem { mark, ..self }
    }

    /// With this problem mark.
    #[must_use]
    pub fn status(self, status: PinStatus) -> Self {
        PinItem { status, ..self }
    }
}

/// The tile after the items that adds one.
#[derive(Debug, Clone, PartialEq)]
pub struct PinAdd {
    /// What names it to assistive technology ("Add account").
    pub label: String,
    /// The hover hint ("Add Account").
    pub hint: Option<String>,
    /// Its element, for a menu it opens to hang from.
    pub mounted: EventHandler<MountedEvent>,
    /// It was pressed.
    pub onadd: EventHandler<()>,
}

/// A tile's menu was asked for (a secondary press, the context-menu key): which tile, and where,
/// for the menu to hang from. The grid draws no menu of its own; the caller owns it.
#[derive(Debug, Clone, PartialEq)]
pub struct PinMenu<K> {
    pub key: K,
    pub at: Point,
}

/// The Add tile's key, apart from every index.
const ADD_KEY: &str = "add";

/// A press's point in the surface's own coordinates.
fn point(event: &PointerEvent) -> Point {
    let at = event.client_coordinates();
    Point {
        x: Px(narrow::f32_of(at.x)),
        y: Px(narrow::f32_of(at.y)),
    }
}

/// How a tile stands in the drag now: the one held is the source, the one a drop would land on
/// is the target, every other is idle.
fn drop_state<K: PartialEq>(phase: &DragPhase<K>, key: &K, index: usize) -> DropState {
    match phase {
        DragPhase::Live { key: held, .. } if held == key => DropState::Source,
        DragPhase::Live {
            target: Some(target),
            ..
        } if *target == index => DropState::Target,
        DragPhase::Idle | DragPhase::Pending { .. } | DragPhase::Live { .. } => DropState::Idle,
    }
}

/// The grid of `items`, `selected` being the one that is the list's filter. `onpick` hears a
/// press on a tile; with `onreorder` a tile can be dragged (past 3 px) onto another's place and
/// the new order comes back as the keys in order. A drag never also picks. `onstatus` hears the
/// key of a tile whose `Attention` mark was pressed; that press is not a pick and starts no drag.
/// `onmenu` hears a secondary press on a tile, with where it was; only a primary press picks, so
/// asking for a tile's menu never also changes the filter. `dimmed` fades the items and not the Add
/// tile, where what is beside them is of no one of them; a dimmed tile is still pressed.
#[component]
pub fn PinTiles<K: Clone + PartialEq + 'static>(
    label: String,
    items: Vec<PinItem<K>>,
    #[props(default)] selected: Option<K>,
    #[props(default)] dimmed: bool,
    #[props(default)] add: Option<PinAdd>,
    onpick: EventHandler<K>,
    #[props(default)] onreorder: Option<EventHandler<Vec<K>>>,
    #[props(default)] onstatus: Option<EventHandler<K>>,
    #[props(default)] onmenu: Option<EventHandler<PinMenu<K>>>,
    #[props(default)] common: Common,
) -> Element {
    let drag = use_drag::<K>(DRAG_THRESHOLD);
    let elements = use_hook(|| CopyValue::new(Vec::<Option<Rc<MountedData>>>::new()));
    let mut kept = use_hook(|| CopyValue::new(false));
    let order: Vec<K> = items.iter().map(|item| item.key.clone()).collect();
    let phase = drag.phase();
    let mut finish = {
        let order = order.clone();
        move || {
            let live = matches!(drag.phase(), DragPhase::Live { .. });
            let dropped = drag.up();
            if live {
                kept.set(true);
            }
            if let (Some((key, to)), Some(onreorder)) = (dropped, onreorder) {
                onreorder.call(moved(&order, &key, to));
            }
        }
    };
    let mut leave = finish.clone();
    let class = common.class(css::ds_pin_tiles);
    let data = common.data_attributes();
    let name = common.aria_label.clone().unwrap_or(label);
    let tiles = items.into_iter().enumerate().map(|(index, item)| {
        let PinItem {
            key,
            face,
            unread,
            mark,
            status,
        } = item;
        let selection = Some(key.clone()) == selected;
        let state = drop_state(&phase, &key, index);
        let picked = key.clone();
        let held = key.clone();
        let flagged = key.clone();
        let hook = EventHandler::new(move |event: MountedEvent| {
            let mut elements = elements;
            let mut list = elements.write();
            if list.len() <= index {
                list.resize(index + 1, None);
            }
            list[index] = Some(event.data());
        });
        rsx! {
            PinTile {
                key: "{index}",
                face,
                selection,
                unread,
                drop: state,
                mark,
                status,
                onstatus: onstatus.map(|onstatus| {
                    EventHandler::new(move |()| onstatus.call(flagged.clone()))
                }),
                onpointerdown: onreorder.map(|_| {
                    EventHandler::new(move |event: PointerEvent| {
                        if !matches!(event.trigger_button(), None | Some(MouseButton::Primary)) {
                            return;
                        }
                        drag.down(held.clone(), point(&event));
                        let rects = elements.peek().clone();
                        spawn(async move {
                            let mut measured = Vec::new();
                            for element in rects.into_iter().flatten() {
                                measured.extend(client_rect(&element).await);
                            }
                            drag.set_targets(measured);
                        });
                    })
                }),
                onclick: move |press: Press| match press.button {
                    PointerButton::Primary => {
                        if kept.replace(false) {
                            return;
                        }
                        onpick.call(picked.clone());
                    }
                    PointerButton::Secondary => {
                        if let Some(onmenu) = onmenu {
                            onmenu.call(PinMenu { key: picked.clone(), at: press.at });
                        }
                    }
                    PointerButton::Middle => {}
                },
                common: Common { mounted: Some(hook), ..Common::default() },
            }
        }
    });
    rsx! {
        div {
            class,
            id: common.id.clone(),
            role: "group",
            "aria-label": name,
            "data-dimmed": dimmed.then_some("true"),
            onmounted: move |event| common.mounted(event),
            onpointermove: move |event| drag.moved(point(&event)),
            onpointerup: move |_| finish(),
            onpointerleave: move |_| leave(),
            ..data,
            {tiles}
            if let Some(PinAdd { label, hint, mounted, onadd }) = add {
                PinTile {
                    key: "{ADD_KEY}",
                    face: PinFace::Add { label, hint },
                    common: Common { mounted: Some(mounted), ..Common::default() },
                    onclick: move |_| onadd.call(()),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::drop_state;
    use ui_components::base::geometry::units::{Point, Px};
    use ui_components::base::vocab::DropState;
    use ui_components::motion::drag::DragPhase;

    #[test]
    fn a_live_drag_marks_its_source_and_its_target_only() {
        // (tile key, tile index, state)
        const CASES: &[(char, usize, DropState)] = &[
            ('a', 0, DropState::Source),
            ('b', 1, DropState::Idle),
            ('c', 2, DropState::Target),
        ];
        let at = Point {
            x: Px(0.0),
            y: Px(0.0),
        };
        let live = DragPhase::Live {
            key: 'a',
            at,
            target: Some(2),
        };
        for &(key, index, want) in CASES {
            assert_eq!(drop_state(&live, &key, index), want, "{key}");
        }
        for idle in [DragPhase::Idle, DragPhase::Pending { key: 'a', from: at }] {
            assert_eq!(drop_state(&idle, &'a', 0), DropState::Idle);
        }
    }
}
