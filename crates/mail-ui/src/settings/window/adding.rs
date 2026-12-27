//! Add Account…, wherever Settings offers it: the "+" after the account tiles ([`super::tiles`]), and
//! [`NoAccounts`], which stands in for a page of an account's while there is none.

use dioxus::prelude::*;
use mail_ui_kit::add_account::Join;
use mail_ui_kit::press::on_primary;
use mail_ui_model::copy;
use ui_components::components::fields::field_row::FieldRow;
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::style::tokens::control_size::ControlSize;

/// The Add Account… the pages that need an account offer: its press, the menu of the providers
/// that sign in straight in the browser while it is open, and the element it hangs from.
#[derive(Clone, Copy)]
pub struct Adding {
    offered: Signal<Option<Vec<(mail_domain::OAuthIssuer, String)>>>,
    anchor: Signal<Option<MountedRef>>,
}

impl std::fmt::Debug for Adding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Adding(..)")
    }
}

/// An [`Adding`] for the component that calls it; draw its [`Adding::menu`] beside the element
/// that is given [`Adding::mounted`] and starts it.
pub fn use_adding() -> Adding {
    Adding {
        offered: use_signal(|| None),
        anchor: use_signal(|| None),
    }
}

impl Adding {
    /// Start adding an account that joins no Space: Settings is every account, in no Space.
    pub fn start(mut self) {
        mail_ui_kit::add_account::direct::add_from(Join::Nowhere, move |offered| {
            self.offered.set(Some(offered))
        });
    }

    /// The `mounted` of the element the menu hangs from.
    pub fn mounted(mut self) -> EventHandler<MountedEvent> {
        EventHandler::new(move |event: MountedEvent| {
            self.anchor.set(Some(MountedRef(event.data())));
        })
    }

    /// The menu while it is open.
    pub fn menu(mut self) -> Element {
        let Some(redirects) = (self.offered)() else {
            return rsx! {};
        };
        rsx! {
            mail_ui_kit::add_account::direct::AddMenu {
                anchor: (self.anchor)(),
                redirects,
                join: Join::Nowhere,
                on_close: move |()| self.offered.set(None),
            }
        }
    }
}

/// The row that says there is no account yet, with Add Account… beside it: for a section of a
/// page that has no account to show.
#[component]
pub fn NoAccounts() -> Element {
    let adding = use_adding();
    rsx! {
        FieldRow { label: copy::empty::ADD_AN_ACCOUNT_FIRST,
            Button {
                label: copy::controls::ADD_ACCOUNT,
                size: ControlSize::Small,
                common: Common {
                    aria_label: Some(copy::aria::ADD_ACCOUNT.to_owned()),
                    mounted: Some(adding.mounted()),
                    ..Common::default()
                },
                onclick: on_primary(move || adding.start()),
            }
        }
        {adding.menu()}
    }
}
