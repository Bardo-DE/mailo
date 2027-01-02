//! Who has written, how often, when last, and whether you have written back.
//!
//! One grouped read of the client ([`mail_core::client::Stored::sender_history`]): nothing written.
//! It is asked once per move of the store and shared, never per hover, and the search bar ranks
//! people from the same answer.

use crate::motion::{Restore, motion, offer_restore, tell_through};
use crate::view::Shell;
use dioxus::prelude::*;
use jiff::Timestamp;
use mail_core::client::Client;
use mail_core::client::search::{Affinity, SenderStats};
use mail_domain::ThreadId;
use mail_ui_model::copy;
use std::collections::HashMap;
use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::prelude::*;
use ui_components::root::common::Common;

/// Whether the window is asking to clear History.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Clearing {
    #[default]
    NotAsked,
    Asked,
}

/// Ask whether to clear History.
pub fn ask_clear(mut shell: Signal<Shell>) {
    shell.write().clearing = Clearing::Asked;
}

/// Take `thread` out of History, and say so with an Undo.
pub fn remove(thread: ThreadId) {
    let client = crate::live::client();
    let motion = motion();
    dioxus::core::spawn_forever(async move {
        match client.history().forget(thread).await {
            Ok(Some(had)) => {
                let said = copy::toasts::REMOVED_FROM_HISTORY.to_owned();
                if let Err(said) = offer_restore(motion, said, Restore::Opened(had)) {
                    log::warn!("{said}: no window to offer it back in");
                }
            }
            // Gone from History already.
            Ok(None) => {}
            Err(why) => tell_through(
                motion,
                crate::remedy::plainly(copy::errors::NOT_KEPT_HERE, why),
            ),
        }
    });
}

fn cleared(mut shell: Signal<Shell>) {
    shell.write().clearing = Clearing::NotAsked;
    let scope = shell.peek().listed_scope();
    let client = crate::live::client();
    let motion = motion();
    dioxus::core::spawn_forever(async move {
        match client.history().clear(scope, Timestamp::now()).await {
            Ok(()) => tell_through(motion, copy::toasts::HISTORY_CLEARED.to_owned()),
            Err(why) => tell_through(
                motion,
                crate::remedy::plainly(copy::errors::NOT_KEPT_HERE, why),
            ),
        }
    });
}

/// The question Clear History… asks: only its destructive button clears.
#[component]
pub fn ClearHistoryAlert(shell: Signal<Shell>) -> Element {
    let close = move || shell.write_unchecked().clearing = Clearing::NotAsked;
    rsx! {
        Alert {
            title: copy::titles::CLEAR_HISTORY.to_owned(),
            message: Some(TextLine::from(copy::confirm::CLEAR_HISTORY.to_owned())),
            style: AlertStyle::Critical,
            buttons: vec![
                AlertButton::new(
                    copy::controls::CLEAR_HISTORY,
                    AlertRole::Destructive,
                    EventHandler::new(move |()| cleared(shell)),
                )
                .with_common(Common {
                    aria_label: Some(copy::controls::CLEAR_HISTORY.to_owned()),
                    ..Common::default()
                }),
                AlertButton::new(
                    copy::controls::CANCEL,
                    AlertRole::Cancel,
                    EventHandler::new(move |()| close()),
                ),
            ],
        }
    }
}

/// One sender, as the sender card shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sender {
    /// The display name they used most recently, when they gave one.
    pub name: Option<String>,
    /// Conversations with a message from them.
    pub threads: u32,
    /// Their newest message.
    pub last: Timestamp,
    /// Whether one of your accounts has sent them anything.
    pub replied: bool,
}

/// Every sender the client holds mail from, keyed by lower-cased address.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct History {
    by_email: HashMap<String, Sender>,
}

impl History {
    /// The history of `email`, matched ASCII-case-insensitively.
    pub fn get(&self, email: &str) -> Option<&Sender> {
        self.by_email.get(&email.to_ascii_lowercase())
    }

    /// The ranker's view of the same history.
    pub fn affinity(&self) -> Affinity {
        let mut affinity = Affinity::default();
        for (email, sender) in &self.by_email {
            affinity.insert(
                email,
                SenderStats {
                    threads: sender.threads,
                    replied: sender.replied,
                },
            );
        }
        affinity
    }

    /// Display names by address, for the menu's People rows.
    pub fn names(&self) -> HashMap<String, String> {
        self.by_email
            .iter()
            .filter_map(|(email, sender)| Some((email.clone(), sender.name.clone()?)))
            .collect()
    }
}

/// Every sender the client holds mail from, with the addresses your own accounts have written
/// to. An error reads as an empty history — the cards then say
/// "first mail", which is the cautious thing for them to say.
pub async fn history(client: &Client) -> History {
    let by_email = client
        .stored()
        .sender_history()
        .await
        // An error reads as an empty history, as the doc says.
        .unwrap_or_default()
        .into_iter()
        .map(|record| {
            let name = record.name.filter(|name| !name.trim().is_empty());
            (
                record.email,
                Sender {
                    name,
                    threads: record.threads,
                    last: record.last,
                    replied: record.replied,
                },
            )
        })
        .collect();
    History { by_email }
}
