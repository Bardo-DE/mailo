//! An account's Advanced page, pushed over its own: its servers and how it signs in, how much of
//! its storage its server says is used, whether its labels are kept there, which folder plays each
//! role, and the relay that tells mailo of a Microsoft account's new mail.
//!
//! The storage is asked for once as the page opens, without the page waiting, where the server
//! keeps a quota (IMAP's `QUOTA`, JMAP's quotas). Its row is left out until the server answers,
//! and for good when it cannot or keeps none: a server that is slow or away must not hold the page
//! up or fill it with an error.

use super::{edit, use_storage, words};
use crate::settings::window::push_relay::PushRelay;
use dioxus::prelude::*;
use mail_ui_kit::data::{AccountRow, use_account_rows};
use mail_ui_kit::need::use_needs;
use mail_ui_model::copy;
use ui_components::components::content::label::Label;
use ui_components::components::fields::field_row::FieldRow;
use ui_components::prelude::*;

#[component]
pub fn Advanced(row: AccountRow) -> Element {
    let storage = use_storage(row.id.clone(), use_account_rows(), use_needs());
    rsx! {
        Form {
            FormSection { title: Some(copy::headers::SERVERS.to_owned()),
                for line in words::settings(&row.plan).into_iter().chain(storage.as_ref().map(words::storage)) {
                    FieldRow { key: "{line.label}", label: line.label,
                        Label { text: line.value }
                    }
                }
            }
            if !row.is_local() {
                edit::KeepLabels { row: row.clone() }
                edit::FolderRoles { row: row.clone() }
            }
            if row.plan.incoming.caps().relayed {
                FormSection {
                    PushRelay { row: row.clone() }
                }
            }
        }
    }
}
