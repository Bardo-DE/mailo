//! What mailo puts on a the UI kit component's own element.

use crate::style::css;
use dioxus::prelude::*;
use mail_ui_model::copy;
use ui_components::components::fields::text_field_model::Invalid;
use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::motion::detail::stamp::EventStamp;
use ui_components::prelude::Validity;
use ui_components::prelude::{Alert, Icon, IconSize, RowLeading, TextLine, TileFace};
use ui_components::root::common::Common;
use ui_components::root::pass_through::{DataAttr, DataName, ExtraClass};
use ui_components::style::icon::family::PlateFamily;
use ui_components::style::icon::render::Glyph;
use ui_components::style::tokens::hex::{Colour, Hex};
use ui_components::style::tokens::person::PersonSwatch;

/// A component's own layout class: the UI kit writes it after its own, never in place of one, so a
/// mailo rule can size or place the element without naming a `ds-` class. the UI kit refuses a `ds-`
/// class here (its prefix is reserved), and a refused class is dropped; a debug build says so,
/// since every class passed is a literal and a dropped one silently undoes its rule.
pub fn classed(class: &str) -> Common {
    let extra_class = ExtraClass::parse(class);
    debug_assert!(
        extra_class.is_ok(),
        "the UI kit refuses the class {class:?}"
    );
    Common {
        extra_class: extra_class.ok(),
        ..Common::default()
    }
}

/// A sheet's own class: it hangs from the card's top edge, which is where the frame's inset
/// ends, and not from the window's (the UI kit's `Attach::Window` is the window's; a sheet has no
/// attachment to a pane, which is a the UI kit request).
pub fn in_card() -> Common {
    classed(css::in_card)
}

/// A failure the person has to see, as a dialog: `title`, the reason under it, and OK, which
/// (as Escape does) calls `onclose`. Settings says a failure only so; nothing it says is a
/// caption or a banner.
#[component]
pub fn Problem(title: String, why: String, onclose: EventHandler<()>) -> Element {
    rsx! {
        Alert {
            title,
            message: Some(TextLine::from(copy::sentence(&why))),
            style: AlertStyle::Warning,
            buttons: vec![AlertButton::new(copy::controls::OK, AlertRole::Normal, onclose)],
            on_dismiss: Some(onclose),
        }
    }
}

/// The failure `said` holds, if it holds one, as a [`Problem`] titled `title`; OK clears it. A
/// success is not said: what it did shows on the page.
#[component]
pub fn Told(title: String, said: Signal<Option<Result<String, String>>>) -> Element {
    let Some(Err(why)) = said() else {
        return rsx! {};
    };
    let mut said = said;
    rsx! { Problem { title, why, onclose: move |()| said.set(None) } }
}

/// A grouped row's leading tile, as System Settings leads a pane's row: `icon` drawn in one of
/// design/08's plate families, in the UI kit's paint for the scheme, so mailo picks a family and
/// never a colour.
pub fn tile(icon: Icon, family: PlateFamily) -> RowLeading {
    RowLeading::Tile(TileFace::Plate(icon, family))
}

/// What leads a row that adds something (Add Account…, New Space, New Rule, a key to import): a
/// bare plus, plain where the rows above it lead with colour (`style/settings.css`).
pub fn add_mark() -> RowLeading {
    RowLeading::Element(rsx! {
        span { class: css::add_mark,
            Glyph { icon: Icon::Plus, size: IconSize::Compact }
        }
    })
}

/// A row of mutually exclusive buttons. The caller's options say which is on, and the
/// pick comes back as that option's position. The UI kit's `SegmentedControl` is the control.
#[component]
pub fn Seg(label: String, options: Vec<(String, bool)>, on_pick: EventHandler<usize>) -> Element {
    let value = options.iter().position(|(_, on)| *on).unwrap_or(0);
    let choices = options
        .into_iter()
        .enumerate()
        .map(|(index, (name, _))| ui_components::prelude::Choice::new(index, name))
        .collect::<Vec<_>>();
    rsx! {
        ui_components::prelude::SegmentedControl::<usize> {
            label,
            choices,
            tracking: ui_components::components::controls::segmented::Tracking::SelectOne(value),
            onchange: move |index| on_pick.call(index),
        }
    }
}

/// A `data-<name>` of mailo's own on a the UI kit component: where a hover card or a test finds the
/// thing the element stands for.
pub fn tagged(name: &'static str, value: impl Into<String>) -> Common {
    Common {
        data: DataName::parse(name)
            .map(|name| vec![DataAttr::new(name, value)])
            .unwrap_or_default(),
        ..Common::default()
    }
}

/// A stored `#rrggbb` as the UI kit's colour. A Space file hand-edited to something else draws in
/// the first swatch rather than failing.
pub fn hex_colour(text: &str) -> Colour {
    Colour::Solid(Hex::parse(text).unwrap_or_else(|| PersonSwatch::nth(0).hex()))
}

/// A refusal the UI kit's field draws under itself: the words, and one stamp for each phrasing.
pub fn refusal(why: Option<&str>) -> Validity {
    match why {
        None => Validity::Valid,
        Some(why) => Validity::Invalid(Invalid {
            message: why.to_owned().into(),
            stamp: EventStamp(u32::try_from(why.len()).unwrap_or(0)),
        }),
    }
}
