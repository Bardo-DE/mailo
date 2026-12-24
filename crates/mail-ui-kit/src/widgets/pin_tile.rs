//! `PinTile`: one square tile of the pinned grid above a sidebar's list:
//! an account in this Space, the "All" tile, or the tile that adds one.
//!
//! One component for the three faces; the account's unread count is a `Badge`, and a drag over it
//! draws the list's drop line at its leading edge. Grouping, reordering and the Add tile's place
//! are `PinTiles`.
//!
//! An account's problem mark sits on its tile, as macOS Mail puts it beside the account: a
//! [`PinStatus`] in the top-left corner, the one corner the tile leaves free (the unread `Badge`
//! is top right, the provider's mark bottom right). `Attention` is the warning glyph, named by
//! its reason (a tooltip and the glyph's `aria-label`) and, with `onstatus`, a press of its own
//! that never also presses the tile or starts its drag; `Busy` is a Mini spinner that turns only
//! while its `Operation` runs (R4).

stylance::import_style!(pub(super) css, "pin_tile.css");

// The UI kit's own parts, as they sit in this one.
const _: &[&str] = &[
    css::ds_avatar,
    css::ds_badge,
    css::ds_hover_target,
    css::ds_provider,
];

use dioxus::prelude::*;
use mail_ui_model::copy::aria;
use ui_components::base::press::Press;
use ui_components::base::vocab::{DropState, aria_word};
use ui_components::components::content::avatar::{Avatar, AvatarSize, AvatarTone};
use ui_components::components::content::provider_mark::{MarkProvider, MarkStyle, ProviderMark};
use ui_components::components::content::tip_text::TipText;
use ui_components::components::content::title_tip::use_tip;
use ui_components::components::controls::badge::{Badge, BadgeContent, BadgeTone};
use ui_components::components::controls::press::{PressListeners, use_pressing};
use ui_components::components::controls::progress::model::{Progress, ProgressStyle};
use ui_components::components::controls::progress::view::ProgressIndicator;
use ui_components::components::overlays::tooltip::Tooltip;
use ui_components::motion::detail::operation::Operation;
use ui_components::root::common::Common;
use ui_components::style::icon::Icon;
use ui_components::style::icon::render::{Glyph, IconSize};
use ui_components::style::tokens::control_size::ControlSize;
use ui_components::style::tokens::hex::Colour;

/// What a tile shows.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PinFace {
    /// Every account: the inbox glyph.
    All,
    /// One account.
    Account {
        /// Its letter.
        initial: char,
        /// Its colour.
        colour: Colour,
        /// Its provider's mark.
        provider: MarkProvider,
        /// Its address, which names the tile to assistive technology.
        address: String,
    },
    /// The tile after the accounts that adds one: a plus in a dashed ring, quiet until hovered.
    /// It is an action, not a filter: never selected, no count.
    Add {
        /// What names it to assistive technology ("Add account").
        label: String,
        /// The hover hint ("Add Account"), when the app wants one.
        hint: Option<String>,
    },
}

/// An account's problem mark on its tile.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum PinStatus {
    /// Nothing to say: no mark.
    #[default]
    Quiet,
    /// The account is working (syncing, signing in): a Mini spinner in the corner, turning only
    /// while the `Operation` is `Running` (R4).
    Busy(Operation),
    /// The account needs the person (a rejected password, an unreachable server): the warning
    /// glyph in the corner, with `why` as its tooltip and its accessible name.
    Attention {
        /// What is wrong, in a sentence.
        why: String,
    },
}

impl PinStatus {
    /// The `data-status` word, none for a quiet tile.
    fn slug(&self) -> Option<&'static str> {
        match self {
            PinStatus::Quiet => None,
            PinStatus::Busy(_) => Some("busy"),
            PinStatus::Attention { .. } => Some("attention"),
        }
    }
}

impl PinFace {
    /// The `data-face` word.
    fn slug(&self) -> &'static str {
        match self {
            PinFace::All => "all",
            PinFace::Account { .. } => "account",
            PinFace::Add { .. } => "add",
        }
    }
}

/// What names the tile, before its unread count: an account's is its address.
fn label(face: &PinFace) -> String {
    match face {
        PinFace::All => aria::ALL_ACCOUNTS.to_owned(),
        PinFace::Add { label, .. } => label.clone(),
        PinFace::Account { address, .. } => address.clone(),
    }
}

/// A pinned tile. `selection` is whether it is the list's filter (`aria-pressed`, the plate
/// under it, and an account's colour at full strength); `unread` is the `Badge` on its corner
/// (zero draws none). `drop` is its part in a drag: `Source` while it is the one being dragged,
/// `Target` while a drop would land before it (the drop line). `mark` is how the provider is
/// drawn, the letter or the favicon the app supplies. `status` is the account's problem mark
/// (top-left corner); `onstatus` hears a press on its `Attention` glyph, which is not a press on
/// the tile. `onpointerdown` hears the press that may become a drag; `onclick` the press itself.
#[component]
pub fn PinTile(
    face: PinFace,
    #[props(default)] selection: bool,
    #[props(default)] unread: u32,
    #[props(default)] drop: DropState,
    #[props(default = MarkStyle::Letter)] mark: MarkStyle,
    #[props(default)] status: PinStatus,
    #[props(default)] onstatus: Option<EventHandler<()>>,
    #[props(default)] onpointerdown: Option<EventHandler<PointerEvent>>,
    onclick: EventHandler<Press>,
    #[props(default)] common: Common,
) -> Element {
    let mut name = common.aria_label.clone().unwrap_or_else(|| label(&face));
    if unread > 0 && !matches!(face, PinFace::Add { .. }) {
        name = aria::with_unread(&name, u64::from(unread));
    }
    let listen = PressListeners::new(onclick);
    let pressing = use_pressing();
    let class = common.class(css::ds_pin_tile);
    let data = common.data_attributes();
    let filter = !matches!(face, PinFace::Add { .. });
    let slug = face.slug();
    let status_slug = status.slug();
    let mark_of_status = match status {
        PinStatus::Quiet => rsx! {},
        PinStatus::Busy(operation) => rsx! {
            span { class: css::ds_pin_tile_status, "data-status": "busy",
                ProgressIndicator {
                    style: ProgressStyle::Spinner,
                    progress: Progress::Unknown(operation),
                    size: ControlSize::Mini,
                    common: Common { aria_label: Some(aria::WORKING.to_owned()), ..Common::default() },
                }
            }
        },
        PinStatus::Attention { why } => rsx! {
            Tooltip { text: why.clone(),
                span {
                    class: css::ds_pin_tile_status,
                    "data-status": "attention",
                    role: if onstatus.is_some() { "button" } else { "img" },
                    "aria-label": why,
                    // A press here is the badge's own: it neither presses the tile nor starts
                    // its drag.
                    onpointerdown: move |event| event.stop_propagation(),
                    onmousedown: move |event| event.stop_propagation(),
                    onmouseup: move |event| event.stop_propagation(),
                    onclick: move |event| {
                        event.stop_propagation();
                        if let Some(onstatus) = onstatus {
                            onstatus.call(());
                        }
                    },
                    Glyph { icon: Icon::TriangleAlert, size: IconSize::Tiny }
                }
            }
        },
    };
    let hint = match &face {
        PinFace::Add { hint, .. } => hint.clone(),
        PinFace::All | PinFace::Account { .. } => None,
    };
    let tip = use_tip(hint.map(TipText::new));
    let picture = match face {
        PinFace::All => rsx! {
            span { class: css::ds_pin_tile_face, Glyph { icon: Icon::Inbox, size: IconSize::Large } }
        },
        PinFace::Account {
            initial,
            colour,
            provider,
            ..
        } => rsx! {
            Avatar {
                initial,
                size: AvatarSize::Size28,
                tone: AvatarTone::Account(colour),
                muting: !selection,
            }
            ProviderMark { provider, size: ControlSize::Regular, style: mark }
        },
        PinFace::Add { .. } => rsx! {
            span { class: css::ds_pin_tile_face, Glyph { icon: Icon::Plus, size: IconSize::Compact } }
        },
    };
    rsx! {
        button {
            r#type: "button",
            id: common.id.clone(),
            class,
            "data-face": slug,
            "data-selected": (filter && selection).then_some("true"),
            "data-drop": drop.drop_attr(),
            "data-drag": drop.drag_attr(),
            "data-status": status_slug,
            "data-pressed": pressing.attr(),
            "aria-pressed": filter.then(|| aria_word(selection)),
            "aria-label": name,
            title: tip.native(),
            onmouseover: { let tip = tip.clone(); move |event| tip.over(&event) },
            onmousedown: move |event| pressing.pointer_down(&event),
            onmouseleave: {
                let tip = tip.clone();
                move |_| {
                    tip.out();
                    pressing.released();
                }
            },
            onmouseup: move |event| {
                pressing.released();
                listen.mouse_up(&event);
            },
            onpointerdown: {
                let tip = tip.clone();
                move |event| {
                    tip.press();
                    if let Some(handler) = onpointerdown {
                        handler.call(event);
                    }
                }
            },
            onclick: move |event| listen.click(&event),
            oncontextmenu: move |event| listen.context_menu(&event),
            onmounted: {
                let tip = tip.clone();
                move |event| {
                    tip.mounted(&event);
                    common.mounted(event);
                }
            },
            ..data,
            if drop == DropState::Target {
                span { class: css::ds_pin_tile_drop, "aria-hidden": "true" }
            }
            {picture}
            Badge { content: BadgeContent::Number(unread), tone: BadgeTone::Alert, size: ControlSize::Mini }
            {mark_of_status}
        }
        {tip.surface()}
    }
}

#[cfg(test)]
mod tests {
    use super::{PinFace, PinStatus, label};
    use ui_components::components::content::provider_mark::MarkProvider;
    use ui_components::motion::detail::operation::Operation;
    use ui_components::style::tokens::hex::{Colour, Hex};

    #[test]
    fn a_tile_is_quiet_unless_it_has_a_status() {
        assert_eq!(PinStatus::default(), PinStatus::Quiet);
        assert_eq!(PinStatus::Quiet.slug(), None);
        assert_eq!(PinStatus::Busy(Operation::Idle).slug(), Some("busy"));
        let why = "Password rejected".to_string();
        assert_eq!(PinStatus::Attention { why }.slug(), Some("attention"));
    }

    #[test]
    fn a_tile_is_named_by_its_address() {
        let cases = [
            (PinFace::All, "All accounts"),
            (
                PinFace::Account {
                    initial: 'P',
                    colour: Colour::Solid(Hex([0x5b, 0x4f, 0xc4])),
                    provider: MarkProvider::Fastmail,
                    address: "poh@acme.example".to_string(),
                },
                "poh@acme.example",
            ),
            (
                PinFace::Add {
                    label: "Add account".to_string(),
                    hint: None,
                },
                "Add account",
            ),
        ];
        for (face, want) in cases {
            assert_eq!(label(&face), want);
        }
    }
}
