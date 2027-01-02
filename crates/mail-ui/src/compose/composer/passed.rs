//! The message a forward passes on, under what is written: drawn as the reader draws it, not
//! edited, with one cross that leaves it out.

use dioxus::prelude::*;
use mail_ui_kit::composing::DrawsPassed;
use mail_ui_kit::motion::{Deed, Follow};
use mail_ui_kit::press::on_primary;
use mail_ui_model::copy;
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
use ui_components::prelude::*;
use ui_components::root::common::Common;

use super::page::Page;
use crate::compose::css;

/// The block, drawn while the draft passes a message on with its HTML.
#[component]
pub(super) fn PassedBlock(page: Signal<Page>) -> Element {
    let draws = use_hook(try_consume_context::<DrawsPassed>);
    if page.read().original.is_none() {
        return rsx! {};
    }
    // One whose HTML could not be read is not drawn, and can still be left out.
    let passed = page.read().passed.clone();
    rsx! {
        div { class: css::passed_on,
            div { class: css::passed_head,
                Button {
                    bezel: Bezel::Toolbar,
                    label: copy::controls::LEAVE_OUT_ORIGINAL,
                    icon: Icon::X,
                    image: ImagePosition::Only,
                    title: copy::controls::LEAVE_OUT_ORIGINAL.to_owned(),
                    common: Common {
                        aria_label: Some(copy::controls::LEAVE_OUT_ORIGINAL.to_owned()),
                        ..Common::default()
                    },
                    onclick: on_primary(move || leave_out(page)),
                }
            }
            {draws.zip(passed).map(|(draws, passed)| (draws.0)(passed))}
        }
    }
}

/// Send the forward without the message, and offer it back.
fn leave_out(mut page: Signal<Page>) {
    let original = {
        let mut page = page.write();
        let original = page.original.take();
        page.touch();
        original
    };
    let undo = Deed::new(copy::controls::UNDO, move |_, _| {
        let mut page = page;
        // A page since gone has nothing to put it back on.
        if let Ok(mut page) = page.try_write() {
            page.original = original.clone();
            page.touch();
        }
    });
    mail_ui_kit::motion::tell(copy::toasts::ORIGINAL_LEFT_OUT.to_owned(), Follow::Do(undo));
}
