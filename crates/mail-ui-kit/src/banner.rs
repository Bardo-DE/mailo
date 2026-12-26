//! What a banner offers to do about what it says. Every button on an `InlineBanner` is this one,
//! so all of them are the same size and shape. A banner the person can put away has its close
//! button (`onclose`); one without goes when what it says stops being true.

use crate::press::on_primary;
use dioxus::prelude::*;
use ui_components::components::content::icon_source::IconSource;
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::style::tokens::control_size::ControlSize;

/// A banner's button. Named by its words unless `common` names it.
#[component]
pub fn BannerButton(
    #[props(into)] label: String,
    onpress: EventHandler<()>,
    #[props(default)] icon: Option<Icon>,
    #[props(default)] common: Common,
) -> Element {
    let aria_label = common.aria_label.clone().or_else(|| Some(label.clone()));
    rsx! {
        Button {
            label,
            size: ControlSize::Small,
            icon: icon.map(IconSource::Glyph),
            onclick: on_primary(move || onpress.call(())),
            common: Common { aria_label, ..common },
        }
    }
}
