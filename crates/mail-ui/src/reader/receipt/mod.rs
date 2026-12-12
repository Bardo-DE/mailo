//! Read receipts in the reader: a message that asks is answered by the person's setting
//! (`reading.read_receipts`), or by the person, when the setting is to ask each time.
//!
//! Whether a message asks is a header the domain message does not carry, so finding out reads
//! the stored raw message. That is done off the thread that draws, for the thread the reader has
//! open and nowhere else — it is reached from [`Receipts`] only, and a test counts the reads of
//! the app's [`Looks`] — and the answer is kept per message and body there, like the list lookup
//! beside it. A message whose body has not been fetched is [`ReceiptState::Unknown`] and is not
//! answered: fetching it to find out would be a POP3 `RETR`, which marks it read.
//!
//! What asking and answering mean is [`mail_core::client::receipt`]'s, the module `mailo receipt` uses,
//! so the window and the command cannot disagree about it. Under [`ReadReceipts::Never`], the
//! default, nothing is looked up and nothing is answered: the request stays as it came, and a
//! later `mailo receipt` can still answer it. Under [`ReadReceipts::Ask`] each request outside
//! Junk is a small mark in its message's header (and two rows in the message's menu), Send
//! Receipt or Don't Send, and nothing goes until one is chosen. Under [`ReadReceipts::Always`] a
//! receipt is queued the first time a message that asks is read, and only where [`automatic`]
//! says it is safe. Read is the reader's own decision (`reading.mark_read`): a conversation that
//! is left unread, or is waiting out its delay, has not been read, so no receipt goes until it is
//! marked read ([`answers_now`]).

use dioxus::prelude::*;
use email_headers::{ReceiptRequest, ReturnPathCheck};
use jiff::Timestamp;
use mail_core::client::Client;
use mail_core::client::message::Looks;
use mail_core::client::receipt::ReceiptState;
use mail_domain::*;
use mail_ui_model::settings::{MailSettings, ReadReceipts};
use std::sync::Mutex;

use mail_ui_kit::press::on_primary;
use mail_ui_model::copy::{controls, status, tooltips};
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;
use ui_components::root::common::Common;

// One message's standing, with the name of its sender.
pub use mail_core::client::message::Receipt as Standing;

// What a thread's standings are a function of: the messages and the bytes each one has. A body
// that arrives is a new key.
pub use mail_core::client::message::Bodies;

/// What `policy` answers for a message in `mailbox` whose request stands as `state`: a receipt,
/// or nothing at all.
///
/// Pure, so the whole table is a test. Only [`ReadReceipts::Always`] sends, and only for a
/// request nobody has answered, from a message outside Junk, whose receipt goes back to the
/// domain the message came from ([`ReturnPathCheck::Agrees`]). A request whose return path differs,
/// or cannot be told, is left alone: anyone can write `Disposition-Notification-To`, and a
/// receipt to a stranger's address tells the stranger this mailbox reads its mail.
pub fn automatic(
    policy: ReadReceipts,
    state: &ReceiptState,
    mailbox: MailboxRole,
) -> Option<ReceiptAnswer> {
    let ReceiptState::Pending(ask) = state else {
        return None;
    };
    let safe = mailbox != MailboxRole::Spam && matches!(ask.return_path, ReturnPathCheck::Agrees);
    (policy == ReadReceipts::Always && safe).then_some(ReceiptAnswer::Sent)
}

/// Whether, under `policy`, a message in `mailbox` whose request stands as `state` is a question
/// for the person: only under [`ReadReceipts::Ask`], only for a request nobody has answered, and
/// never in Junk, where even the question would tell the person nothing they want to know.
///
/// Pure, so the whole table is a test. A request whose receipt would go to another domain is
/// still asked about, with the address said beside it ([`Question::destination`]): the person
/// decides, knowing where it would go.
pub fn asks(policy: ReadReceipts, state: &ReceiptState, mailbox: MailboxRole) -> bool {
    policy == ReadReceipts::Ask
        && mailbox != MailboxRole::Spam
        && matches!(state, ReceiptState::Pending(_))
}

/// Where a receipt would go, as far as the message's return path says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    /// To the domain the message came back from: nothing to say.
    Agreed,
    /// To these addresses, which are not on that domain.
    Elsewhere(String),
    /// To these addresses, with no return path to compare them with.
    Unchecked(String),
}

/// One request put to the person under [`ReadReceipts::Ask`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub message: MessageId,
    /// The sender's name, else their address.
    pub sender: String,
    pub destination: Destination,
}

/// Where a receipt for `ask` would go, as it is to be said.
pub fn destination(ask: &ReceiptRequest) -> Destination {
    let to = || {
        ask.notify_to
            .iter()
            .map(|to| to.address.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    match ask.return_path {
        ReturnPathCheck::Agrees => Destination::Agreed,
        ReturnPathCheck::Differs { .. } => Destination::Elsewhere(to()),
        // An answer this window does not know is one it has not checked.
        _ => Destination::Unchecked(to()),
    }
}

/// The requests among `standings` that `policy` puts to the person, each looked up again in the
/// client for where its message is now. Blocking: the reader calls it on a blocking thread.
pub fn questions(client: &Client, standings: &[Standing], policy: ReadReceipts) -> Vec<Question> {
    standings
        .iter()
        .filter_map(|standing| {
            let ReceiptState::Pending(ask) = &standing.state else {
                return None;
            };
            let message = client
                .stored()
                .message(standing.message)
                .map_err(|why| {
                    log::warn!("a message that asks for a receipt could not be read: {why}")
                })
                .ok()?;
            if !asks(policy, &standing.state, message.mailbox) {
                return None;
            }
            Some(Question {
                message: standing.message,
                sender: if standing.sender.is_empty() {
                    mail_ui_model::copy::empty::NO_SENDER.to_owned()
                } else {
                    standing.sender.clone()
                },
                destination: destination(ask),
            })
        })
        .collect()
}

/// Held while a receipt is being given, so two windows opening the same message cannot both
/// find it unanswered and both queue one. The client's own answer, read again under it, keeps a
/// message from being answered twice across launches.
static ANSWERING: Mutex<()> = Mutex::new(());

/// Answer, under `policy`, every message among `standings` that asks: look each one up again in
/// the client for where it is now, and queue a receipt through [`mail_core::client::receipt::answer`] where
/// [`automatic`] says to. Returns the messages a receipt was queued for. Blocking: the reader
/// calls it on a blocking thread.
pub fn answer_asked(
    looks: &Looks,
    client: &Client,
    standings: &[Standing],
    policy: ReadReceipts,
    now: Timestamp,
) -> Vec<MessageId> {
    let mut sent = Vec::new();
    for standing in standings {
        let Ok(message) = client.stored().message(standing.message) else {
            continue;
        };
        let Some(given) = automatic(policy, &standing.state, message.mailbox) else {
            continue;
        };
        let _held = ANSWERING.lock().unwrap_or_else(|held| held.into_inner());
        // `answer` reads the request's state again and refuses one already answered, here or
        // by an earlier launch, so the lock and the client between them send it once.
        match client.receipt().answer(standing.message, given, now) {
            Ok(_) => {
                client.looking(looks).receipt_again(standing.message);
                sent.push(standing.message);
            }
            Err(why) => log::warn!("read receipt: {why}"),
        }
    }
    sent
}

/// The person's answer to one [`Question`]: queue the receipt, or decline it, through
/// [`mail_core::receipt::answer`], which refuses a request already answered. Whether it was kept.
/// Blocking.
pub fn answer_one(
    looks: &Looks,
    client: &Client,
    message: MessageId,
    given: ReceiptAnswer,
    now: Timestamp,
) -> bool {
    let _held = ANSWERING.lock().unwrap_or_else(|held| held.into_inner());
    match client.receipt().answer(message, given, now) {
        Ok(_) => {
            client.looking(looks).receipt_again(message);
            true
        }
        Err(why) => {
            log::warn!("read receipt: {why}");
            false
        }
    }
}

/// The standings already found for every message in `key`, else read for each message and remembered. Runs on a blocking thread.
pub fn lookup(looks: &Looks, client: &Client, key: &Bodies) -> Vec<Standing> {
    client.looking(looks).receipts(key)
}

/// The requests the open thread's messages put to the person under [`ReadReceipts::Ask`], kept
/// for the headers to draw a mark from: the reader provides it, [`Receipts`] fills it, and a
/// message's mark and menu read it ([`ReceiptMark`]). Empty when nothing asks.
#[derive(Debug, Clone, Copy)]
pub struct Asks(pub Signal<Vec<Question>>);

/// Whether a receipt is given on its own now: under [`ReadReceipts::Always`], once the reader has
/// marked what it shows read. Until then the person has not read it, whatever the setting says
/// about opening it ("Never" mark as read never reads it; "After a delay" waits out the delay).
pub fn answers_now(policy: ReadReceipts, settled: bool) -> bool {
    policy == ReadReceipts::Always && settled
}

/// The policy the window's settings hold, or the default for a reader with no window around it.
fn policy_of(settings: Option<Signal<MailSettings>>) -> ReadReceipts {
    settings
        .map(|settings| settings.peek().reading.read_receipts)
        .unwrap_or_default()
}

/// The open thread's requests, answered by the setting, or put to the person under
/// [`ReadReceipts::Ask`] through the reader's [`Asks`]. Draws nothing.
///
/// Keyed by the reader on the thread and its bodies, so a body arriving looks again and one
/// thread's answer is never given for another. The setting is read as the thread opens: changing
/// it later answers the next thread opened, not this one again. A reader with no window around
/// it (a test's) has no settings, and answers nothing. `settled` is whether the reader has
/// decided the thread is read ([`answers_now`]): under Always the answers wait for it.
#[component]
pub fn Receipts(bodies: Bodies, settled: bool) -> Element {
    let looks = mail_ui_kit::cache::use_looks();
    let settings = use_hook(try_consume_context::<Signal<MailSettings>>);
    let client = mail_ui_kit::live::client();
    let asks = try_consume_context::<Asks>();
    // Under Always: once the thread is read, answer what asks, once for this thread and these
    // bodies.
    let answered = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(false)));
    {
        let (looks, client, bodies) = (looks.clone(), client.clone(), bodies.clone());
        use_effect(use_reactive!(|settled| {
            let policy = policy_of(settings);
            if !answers_now(policy, settled) || answered.replace(true) {
                return;
            }
            let (looks, client, bodies) = (looks.clone(), client.clone(), bodies.clone());
            spawn(async move {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "a lookup that panicked answers nothing"
                )]
                let _ = tokio::task::spawn_blocking(move || {
                    let standings = lookup(&looks, &client, &bodies);
                    answer_asked(&looks, &client, &standings, policy, Timestamp::now());
                })
                .await;
            });
        }));
    }
    let asked = {
        let looks = looks.clone();
        let client = client.clone();
        use_resource(move || {
            let bodies = bodies.clone();
            let looks = looks.clone();
            let client = client.clone();
            let policy = policy_of(settings);
            async move {
                let asked = tokio::task::spawn_blocking(move || match policy {
                    // Always answers when the thread is read, below; Never has nothing to find.
                    ReadReceipts::Never | ReadReceipts::Always => Vec::new(),
                    ReadReceipts::Ask => {
                        let standings = lookup(&looks, &client, &bodies);
                        questions(&client, &standings, policy)
                    }
                })
                .await;
                // A lookup that panicked asks nothing; the reader goes on without the mark.
                asked.unwrap_or_default()
            }
        })
    };
    use_effect(move || {
        if let (Some(Asks(mut asks)), Some(found)) = (asks, asked.read().as_ref()) {
            asks.set(found.clone());
        }
    });
    // A thread left takes its questions with it.
    use_drop(move || {
        if let Some(Asks(mut asks)) = asks {
            asks.set(Vec::new());
        }
    });
    rsx! {}
}

/// The key of Send Receipt in a message's menu and its mark's popover.
pub const SEND_KEY: &str = "receipt-send";
/// The key of Don't Send in a message's menu and its mark's popover.
pub const DECLINE_KEY: &str = "receipt-decline";

/// The two answers, as menu rows.
pub fn items() -> Vec<mail_ui_kit::menu::MenuItem> {
    use mail_ui_kit::menu::MenuItem;
    vec![
        MenuItem::icon(SEND_KEY, Icon::Send, controls::SEND_RECEIPT),
        MenuItem::icon(DECLINE_KEY, Icon::X, controls::DONT_SEND_RECEIPT),
    ]
}

/// What the answer a menu key stands for is, if it is one of the two.
pub fn answer_of(key: &str) -> Option<ReceiptAnswer> {
    match key {
        SEND_KEY => Some(ReceiptAnswer::Sent),
        DECLINE_KEY => Some(ReceiptAnswer::Declined),
        _ => None,
    }
}

/// The request `message` puts to the person, if it puts one.
pub fn question_of(message: MessageId) -> Option<Question> {
    let Asks(asks) = try_consume_context::<Asks>()?;
    asks.read()
        .iter()
        .find(|ask| ask.message == message)
        .cloned()
}

/// Where a receipt would go when that is not plainly back to the sender: the line a popover
/// and a menu say under their rows.
pub fn destination_note(question: &Question) -> Option<String> {
    match &question.destination {
        Destination::Agreed => None,
        Destination::Elsewhere(to) => Some(status::receipt_goes_elsewhere(to)),
        Destination::Unchecked(to) => Some(status::receipt_goes_unchecked(to)),
    }
}

/// Give `answer` to the request of `message`: queue the receipt, or decline it, off the thread
/// that draws, and take the mark away once it is kept, not before: taking it away first would
/// end this component, and the task with it, before the answer was given. A second press
/// meanwhile is refused by `answer`, which finds the request answered.
pub fn give(message: MessageId, answer: ReceiptAnswer) {
    let looks =
        try_consume_context::<std::sync::Arc<Looks>>().unwrap_or_else(mail_ui_kit::cache::looks);
    let client = mail_ui_kit::live::client();
    let asks = try_consume_context::<Asks>();
    spawn(async move {
        let kept = tokio::task::spawn_blocking(move || {
            answer_one(&looks, &client, message, answer, Timestamp::now())
        })
        .await
        .unwrap_or(false);
        if !kept {
            // The mark stays, so the person can answer again, and the failure is said.
            mail_ui_kit::motion::tell(
                mail_ui_model::copy::errors::RECEIPT_NOT_KEPT.to_owned(),
                mail_ui_kit::motion::Follow::Nothing,
            );
            return;
        }
        if let Some(Asks(mut asks)) = asks {
            asks.write().retain(|ask| ask.message != message);
        }
    });
}

/// The small receipt mark in the header of a message that asks for a read receipt under
/// [`ReadReceipts::Ask`], and nothing for any other. Clicking it opens a popover with Send
/// Receipt and Don't Send. Ignoring it sends nothing.
#[component]
pub fn ReceiptMark(message: MessageId) -> Element {
    let mut open = use_signal(|| false);
    let mut at = use_signal(|| None::<MountedRef>);
    let Some(question) = question_of(message) else {
        return rsx! {};
    };
    rsx! {
        Button {
            bezel: Bezel::Inline,
            image: ImagePosition::Only,
            icon: Icon::MailOpen,
            label: tooltips::ASKS_FOR_A_RECEIPT,
            title: Some(tooltips::ASKS_FOR_A_RECEIPT.to_owned()),
            common: Common {
                id: Some(mark_id(message)),
                aria_label: Some(tooltips::ASKS_FOR_A_RECEIPT.to_owned()),
                mounted: Some(EventHandler::new(move |event: MountedEvent| at.set(Some(MountedRef(event.data()))))),
                ..Common::default()
            },
            onclick: on_primary(move || open.set(!open())),
        }
        if open() {
            mail_ui_kit::menu::Floating {
                placement: MenuPlacement::Popup,
                anchor: at(),
                title: tooltips::ASKS_FOR_A_RECEIPT.to_owned(),
                items: items(),
                note: destination_note(&question),
                on_pick: move |key: String| {
                    open.set(false);
                    if let Some(answer) = answer_of(&key) {
                        give(message, answer);
                    }
                },
                on_close: move |()| open.set(false),
            }
        }
    }
}

/// The id of `message`'s receipt mark.
pub fn mark_id(message: MessageId) -> String {
    format!("receipt-mark-{message}")
}
