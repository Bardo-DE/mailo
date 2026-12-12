//! A message body that is still on the server, and an attachment being saved.
//!
//! The states are `mail_core::client::fetch`'s pure machines (`Body`, `Download`); this file is what the
//! reader draws for each, in words a person reads, and the two places that start the work.
//!
//! What can fail is a network call, so both calls go through [`Fetchers`]: the window runs the
//! real ones, a test provides its own and never touches a network.

use dioxus::prelude::*;
use mail_core::client::Client;
use mail_core::client::fetch::{Body as BodyState, BodyEffect, BodyEvent};
use mail_domain::AccountId;
use mail_domain::{MessageId, Retry};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use ui_components::prelude::*;
use ui_components::root::common::Common;

use mail_ui_kit::need::Need;
use mail_ui_kit::press::on_primary;
use mail_ui_kit::reauth::{SIGN_IN, SignAgain};

type BodyFetch = dyn Fn(Client, MessageId) -> Result<(), (Retry, String)> + Send + Sync;
type PartFetch =
    dyn Fn(&Client, MessageId, &mail_domain::Section) -> Result<(), String> + Send + Sync;

/// The two network calls the reader makes. Provided as context by a test; the window uses
/// [`Fetchers::default`].
#[derive(Clone)]
pub struct Fetchers {
    /// Download one message's body into the client.
    pub body: Arc<BodyFetch>,
    /// Download one attachment (by IMAP section or Graph id) into the client.
    pub part: Arc<PartFetch>,
}

impl std::fmt::Debug for Fetchers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fetchers").finish_non_exhaustive()
    }
}

impl Default for Fetchers {
    fn default() -> Self {
        Fetchers {
            body: Arc::new(|client, message| client.net().fetch_body(message)),
            part: Arc::new(|client, message, section| {
                client
                    .net()
                    .fetch_part(message, section)
                    .map_err(String::from)
            }),
        }
    }
}

pub(super) fn fetchers() -> Fetchers {
    try_consume_context::<Fetchers>().unwrap_or_default()
}

// --- Copy -------------------------------------------------------------------------------------

/// What the person can do about a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Again {
    /// Try again.
    Offer,
    /// Trying again cannot help until the person gives what the account needs: Sign In is
    /// offered instead.
    SignIn(Need),
    /// Trying again cannot help: the account does not work this way.
    Withhold,
}

impl Again {
    fn of(retry: &Retry) -> Again {
        match retry {
            Retry::Now | Retry::After(_) => Again::Offer,
            Retry::NeedsReauth => Again::SignIn(Need::SignIn),
            Retry::NeedsGrant => Again::SignIn(Need::Allow),
            Retry::Fatal => Again::Withhold,
        }
    }
}

/// What the body area shows for one state.
#[derive(Debug, Clone, PartialEq)]
pub enum BodyFace {
    /// The calm prompt with a Download Message button.
    Prompt,
    /// A `Loadable` in this phase; its Retry is offered when `Again::Offer`, its Sign In when
    /// `Again::SignIn`.
    Pane(Phase, Again),
}

pub(super) const PROMPT: &str = "This message isn't downloaded yet.";
pub(super) const DOWNLOAD_MESSAGE: &str = "Download Message";
pub(super) const BODY_FAILED: &str = "Couldn't download this message";

/// Its first line, trimmed to a length a secondary line can hold.
pub fn one_line(why: &str) -> String {
    let line = why.lines().map(str::trim).find(|l| !l.is_empty());
    let line = line.unwrap_or_default();
    let mut chars = line.chars();
    let short: String = chars.by_ref().take(120).collect();
    if chars.next().is_some() {
        format!("{}…", short.trim_end())
    } else {
        short
    }
}

/// The plain-language reason a body could not be fetched. `account` is the address it belongs to.
pub(super) fn body_reason(retry: &Retry, why: &str, account: &str) -> String {
    match retry {
        Retry::NeedsReauth => format!("Sign in to {account} again to download."),
        Retry::NeedsGrant => format!("Allow Mail to use {account} again to download."),
        Retry::Fatal => "This account's messages download on the next sync.".to_owned(),
        Retry::Now | Retry::After(_) => {
            let detail = one_line(why);
            if detail.is_empty() {
                "Check your connection and try again.".to_owned()
            } else {
                format!("Check your connection and try again. ({detail})")
            }
        }
    }
}

/// What the body area draws: `op` is the running operation, made in the handler that began it.
pub fn body_face(state: &BodyState, op: Operation, account: &str) -> BodyFace {
    match state {
        // A body that is here is not drawn by this pane; if the reader still has none to show
        // (the fetch said yes and stored nothing), the prompt is the honest answer.
        BodyState::Missing | BodyState::Here => BodyFace::Prompt,
        BodyState::Fetching => BodyFace::Pane(Phase::Loading(op), Again::Withhold),
        BodyState::Failed { retry, why } => BodyFace::Pane(
            Phase::Failed {
                title: BODY_FAILED.to_owned(),
                description: Some(TextLine::from(body_reason(retry, why, account))),
            },
            Again::of(retry),
        ),
    }
}

/// What a failed attachment download says under its row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub text: String,
    pub detail: String,
    pub again: Again,
}

pub fn download_failure(name: &str, retry: &Retry, why: &str, account: &str) -> Failure {
    let detail = match retry {
        Retry::NeedsReauth => format!("Sign in to {account} again."),
        Retry::NeedsGrant => format!("Allow Mail to use {account} again."),
        _ => one_line(why),
    };
    Failure {
        text: format!("Couldn't download {name}."),
        detail,
        again: Again::of(retry),
    }
}

/// The toast after a save: the folder the file went to, by its name.
pub fn saved_toast(path: &Path) -> String {
    match folder_of(path) {
        Some(folder) => format!("Saved to {folder}"),
        None => "Saved".to_owned(),
    }
}

/// The name of the folder `path` is in.
pub(super) fn folder_of(path: &Path) -> Option<&str> {
    path.parent()
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
}

// --- Store lookups -----------------------------------------------------------------------------

/// The address an account signs in with.
pub(super) async fn account_address(client: &Client, account: AccountId) -> String {
    client
        .stored()
        .account(account)
        .await
        // An account that cannot be read is named as any unnamed one is.
        .ok()
        .flatten()
        .map_or_else(|| "this account".to_owned(), |stored| stored.address)
}

/// Whether opening a headers-only message of this account should fetch it at once: IMAP and
/// Graph can; POP3, JMAP and local accounts get their bodies with a sync.
pub(super) async fn fetches_on_open(client: &Client, account: AccountId) -> bool {
    client
        .stored()
        .account(account)
        .await
        // An account that cannot be read fetches nothing on open.
        .ok()
        .flatten()
        .and_then(|stored| stored.plan.ok())
        .is_some_and(|plan| plan.incoming.caps().fetches_one)
}

/// Fetch a part still on the server, then write it into `dir`. The fetch waits on the
/// application's runtime, so it runs on a blocking thread.
pub(super) async fn fetch_then_save(
    client: &Client,
    fetchers: &Fetchers,
    message: MessageId,
    index: usize,
    dir: &Path,
) -> Result<PathBuf, String> {
    let stored = client
        .stored()
        .message(message)
        .await
        .map_err(|e| e.to_string())?;
    if let Some(attachment) = stored.attachments.get(index)
        && let mail_domain::PartContent::Remote { section } = &attachment.content
    {
        let (client, part, section) = (client.clone(), Arc::clone(&fetchers.part), section.clone());
        tokio::task::spawn_blocking(move || part(&client, message, &section))
            .await
            .map_err(|e| e.to_string())??;
    }
    client
        .attach()
        .save(message, index, dir)
        .await
        .map_err(String::from)
}

// --- The body area ----------------------------------------------------------------------------

/// The body of a message whose body is not stored: a prompt, a spinner, or what went wrong.
///
/// `landed` is the reader's, moved when the body arrives so the reader reads it again.
#[component]
pub(super) fn BodyPane(message: MessageId, account: AccountId, landed: Signal<u64>) -> Element {
    // What the account is called and whether it fetches on open, read once the pane is up.
    let read = use_resource(move || {
        let account = account.clone();
        let client = mail_ui_kit::live::client();
        async move {
            (
                account_address(&client, account.clone()).await,
                fetches_on_open(&client, account).await,
            )
        }
    });
    let Some((address, fetches)) = read.read().clone() else {
        return rsx! {};
    };
    rsx! { BodyFetching { message, address, fetches, landed } }
}

/// [`BodyPane`] once its account is read.
#[component]
fn BodyFetching(
    message: MessageId,
    address: String,
    fetches: bool,
    mut landed: Signal<u64>,
) -> Element {
    // Mail fetches a body when its message is opened; so does this, where the account can. The
    // pane starts as Fetching with no operation yet, and the effect below starts it: an
    // operation's token is made where the work starts, not while drawing.
    let mut state = use_signal(|| {
        if fetches {
            BodyState::Fetching
        } else {
            BodyState::Missing
        }
    });
    let mut op = use_signal(Operation::default);
    let mut begin = move || {
        op.set(Operation::Running(PendingToken::start()));
        let client = mail_ui_kit::live::client();
        let fetch = fetchers().body;
        spawn(async move {
            // `spawn_blocking`: the fetch waits on the application's runtime (`Client::net`).
            // Claimed for as long as it runs, so a body pass that starts meanwhile leaves it to us.
            let done = tokio::task::spawn_blocking(move || {
                let _claim = client.wanted().claim(message);
                fetch(client, message)
            })
            .await;
            let event = match done {
                Ok(Ok(())) => BodyEvent::Arrived,
                Ok(Err((retry, why))) => BodyEvent::Failed { retry, why },
                Err(error) => BodyEvent::Failed {
                    retry: Retry::Now,
                    why: error.to_string(),
                },
            };
            let arrived = event == BodyEvent::Arrived;
            let (to, _) = state.peek().step(event);
            state.set(to);
            op.set(Operation::Idle);
            if arrived {
                landed += 1;
            }
        });
    };
    use_effect(move || {
        if matches!(*state.peek(), BodyState::Fetching) && matches!(*op.peek(), Operation::Idle) {
            begin();
        }
    });
    let mut ask = move || {
        if matches!(*state.peek(), BodyState::Here) {
            state.set(BodyState::Missing);
        }
        let (to, effect) = state.peek().step(BodyEvent::Ask);
        state.set(to);
        if effect == Some(BodyEffect::Fetch) {
            begin();
        }
    };
    let reauth = try_consume_context::<SignAgain>();
    match body_face(&state(), op(), &address) {
        BodyFace::Prompt => rsx! {
            div { class: "body-pane",
                EmptyState {
                    title: PROMPT,
                    action: rsx! {
                        Button {
                            label: DOWNLOAD_MESSAGE,
                            common: Common { aria_label: Some(DOWNLOAD_MESSAGE.to_owned()), ..Common::default() },
                            onclick: on_primary(ask),
                        }
                    },
                }
            }
        },
        BodyFace::Pane(phase, again) => rsx! {
            div { class: "body-pane",
                Loadable {
                    phase,
                    placeholder: super::loading(),
                    onretry: match again {
                        Again::Offer => Some(EventHandler::new(move |()| ask())),
                        Again::SignIn(_) | Again::Withhold => None,
                    },
                    action: match (again, reauth) {
                        (Again::SignIn(need), Some(reauth)) => Some(rsx! {
                            Button {
                                label: SIGN_IN,
                                common: Common { aria_label: Some(format!("{SIGN_IN} to {address}")), ..Common::default() },
                                onclick: on_primary({
                                    let address = address.clone();
                                    move || reauth.ask(&address, need)
                                }),
                            }
                        }),
                        _ => None,
                    },
                    common: Common { aria_label: Some("Message body".to_owned()), ..Common::default() },
                }
            }
        },
    }
}
