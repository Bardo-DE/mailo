//! The root every per-account page of Settings shares (Accounts, Signatures, Rules, Vacation
//! Reply), as System Settings lists its Internet Accounts: a grouped list of the accounts, each by
//! its provider's mark and its address, a chevron row that pushes that account's page for the
//! tab into the tab's own pane. Each tab keeps its pages in its own `PaneStack` (the path is in
//! the window's `Shell`), and gives [`AccountList`] its accounts and what to do when one is
//! opened; the list shows even with one account, so every tab is click first, then edit.
//!
//! A tab's own list actions (Accounts' Add Account… and Other Keys) stand in the `under` slot,
//! below the accounts.
//!
//! With no account at all there is nothing to open: [`NoAccounts`] stands in for the list, saying
//! so with an Add Account… to start from, as the Notifications switches say it.

use dioxus::prelude::*;
use mail_domain::AccountId;
use mail_ui_kit::add_account::Join;
use mail_ui_kit::data::AccountRow;
use mail_ui_kit::key_list::KeyList;
use mail_ui_kit::press::on_primary;
use mail_ui_model::copy;
use ui_components::components::fields::field_row::FieldRow;
use ui_components::components::lists::row::size::RowSize;
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::style::tokens::control_size::ControlSize;

/// The element id of the row that opens `account` on the page whose pane is `pane`, where the
/// keyboard goes back to.
pub fn row_id(pane: &str, account: &AccountId) -> String {
    format!("{pane}-open-{account}")
}

/// The accounts `rows` as a grouped list, a chevron each, in a form with `under` below it.
/// `pane` names the page for its elements' ids; `onopen` hears the one pressed. `statuses` is
/// what a row says under its name besides the address, for the accounts it has one for. The
/// UI kit's row has one accessory, the chevron, so what it says goes on the second line.
#[component]
pub fn AccountList(
    pane: &'static str,
    label: &'static str,
    rows: Vec<AccountRow>,
    onopen: EventHandler<AccountId>,
    #[props(default)] statuses: Vec<(AccountId, String)>,
    #[props(default)] under: Option<Element>,
) -> Element {
    let items: Vec<ListItem<String>> = rows
        .iter()
        .map(|row| {
            let shown = row.shown();
            // The address under a name the person gave: where the name is the address, once is
            // enough.
            let address = (shown != row.address && !row.is_local()).then(|| row.address.clone());
            let status = statuses
                .iter()
                .find(|(id, _)| *id == row.id)
                .map(|(_, status)| status.clone());
            let detail = match (address, status) {
                (Some(address), Some(status)) => {
                    Some(TextLine::from(format!("{address} · {status}")))
                }
                (address, status) => address.or(status).map(TextLine::from),
            };
            let id = row.id.clone();
            ListItem::row(
                row.id.to_string(),
                shown.clone(),
                rsx! {
                    Row {
                        leading: mail_ui_kit::provider_chip::account_mark(row),
                        title: shown.clone(),
                        detail,
                        size: RowSize::Settings,
                        accessory: Accessory::Chevron,
                        onclick: move |_| onopen.call(id.clone()),
                        common: Common {
                            id: Some(row_id(pane, &row.id)),
                            aria_label: Some(copy::aria::details_for(&shown)),
                            ..Common::default()
                        },
                    }
                },
            )
        })
        .collect();
    let ids: Vec<AccountId> = rows.iter().map(|row| row.id.clone()).collect();
    let open_keyed = move |key: String| {
        if let Some(id) = ids.iter().find(|id| id.to_string() == key) {
            onopen.call(id.clone());
        }
    };
    rsx! {
        Form {
            FormSection {
                if rows.is_empty() {
                    NoAccounts {}
                } else {
                    KeyList { label, items, onpick: open_keyed }
                }
            }
            if let Some(under) = under {
                {under}
            }
        }
    }
}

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
