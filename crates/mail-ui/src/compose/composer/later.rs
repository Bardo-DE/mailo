//! Send later, in the window: what Send ▾ › Send Later and the Sends row choose means to the
//! outbox, Choose Time…'s picker, and the list of messages waiting for their time.
//!
//! The times are the snooze menu's, and every time is written by [`when_words`], so "Tomorrow 08:00" reads the same everywhere.

use ui_components::host::measure::MountedRef;

use dioxus::prelude::*;
use jiff::{Timestamp, tz::TimeZone};
use mail_core::client::Client;
use mail_domain::{ChangeId, Draft, DraftId, Patch, SendState};
use mail_logic::undo::{Resend, Undo};
use mail_logic::when::HourCycle;

use super::desk::{Desk, refusal};
use super::page::{Float, Page, When};
use mail_core::client::compose::Leaves;
use mail_ui_kit::menus::when_words;
use mail_ui_kit::motion::{Follow, record, tell};
use mail_ui_kit::space::Scope;
use mail_ui_kit::view::Shell;
use mail_ui_kit::widgets::when_picker::WhenPopover;
use mail_ui_model::copy;

/// The Sends menu's key for Choose Time….
pub const PICK_KEY: &str = "at";
/// And what it says.
pub(crate) const PICK_LABEL: &str = copy::menus::CHOOSE_TIME;

/// What Send does with the Sends row's choice. A time that has already gone is refused, in
/// words, rather than sent at once: the person asked for later, and "now" is not later.
pub fn leaves(
    when: When,
    now: Timestamp,
    zone: &TimeZone,
    clock: HourCycle,
) -> Result<Leaves, String> {
    match when.due(now, zone) {
        None => Ok(Leaves::Now),
        Some(at) if at <= now => Err(passed(at, now, zone, clock)),
        Some(at) => Ok(Leaves::At(at)),
    }
}

fn passed(at: Timestamp, now: Timestamp, zone: &TimeZone, clock: HourCycle) -> String {
    format!(
        "{} has passed. Pick a later time, or send it now.",
        when_words(at, now, zone, clock)
    )
}

/// A time picked: the Sends row's choice.
pub fn choose_time(page: &mut Page, at: Timestamp) {
    page.when = When::At(at);
    page.float = Float::Closed;
    page.touch();
}

/// Choose Time…: the picker hung from `anchor` (Send ▾, or the Sends row's value). Closed without
/// a choice, it leaves the row as it was.
#[component]
pub fn PickTime(page: Signal<Page>, anchor: Option<MountedRef>) -> Element {
    let start = match page.read().when {
        When::At(at) => Some(at),
        _ => None,
    };
    rsx! {
        WhenPopover {
            anchor: mail_ui_kit::menu::anchor_at(anchor),
            start,
            take: copy::controls::SEND_LATER,
            on_chosen: move |at: Timestamp| choose_time(&mut page.write(), at),
            on_close: move |()| page.write().float = Float::Closed,
        }
    }
}

/// Every draft held for later on the accounts `scope` shows, soonest first: what the Scheduled
/// place lists, and whether the sidebar draws it.
pub async fn scheduled(client: &Client, scope: &Scope) -> Vec<Draft> {
    let mut held = Vec::new();
    for (_, account) in client.compose().sending_accounts().await {
        if scope.shows(account.clone()) {
            // An account whose drafts cannot be read lists none.
            held.extend(client.stored().drafts(account).await.unwrap_or_default());
        }
    }
    scheduled_in(held)
}

/// The drafts among `drafts` held for later, soonest first.
pub fn scheduled_in(drafts: Vec<Draft>) -> Vec<Draft> {
    let mut out: Vec<(Timestamp, Draft)> = drafts
        .into_iter()
        .filter_map(|draft| match draft.state {
            SendState::Scheduled { at } => Some((at, draft)),
            _ => None,
        })
        .collect();
    out.sort_by_key(|(at, _)| *at);
    out.into_iter().map(|(_, draft)| draft).collect()
}

/// Cancel Sending, from a queued or scheduled message's menu or page: it goes back to being a
/// draft, in Drafts, and for one that had a time of its own the toast offers it back. Refused (it has started to leave), the reason is said in the
/// toast and nothing changes.
pub async fn cancel_scheduled(shell: Signal<Shell>, draft: DraftId) -> Result<(), String> {
    let client = mail_ui_kit::live::client();
    let held = client
        .stored()
        .draft(draft)
        .await
        .map_err(mail_ui_kit::remedy::told)?;
    let at = match held.state {
        SendState::Scheduled { at } => Some(at),
        // One that failed and is still queued is taken back the same way.
        SendState::Queued | SendState::Failed { .. } => None,
        _ => return Ok(()),
    };
    if let Err(why) = super::life::unsend(&client, draft, Timestamp::now()).await {
        let said = refusal(&why);
        tell(said.clone(), Follow::Nothing);
        return Err(said);
    }
    if let Some(mut desk) = try_consume_context::<Desk>() {
        desk.taken_back.set(Some(draft));
        // The pill was saying this send was scheduled; it is not any more.
        if desk
            .outbox
            .peek()
            .as_ref()
            .is_some_and(|out| out.draft == draft)
        {
            desk.outbox.set(None);
        }
    }
    // One that was to leave at once has no time to be queued again for.
    let Some(at) = at else {
        tell(copy::toasts::SENDING_CANCELLED.to_owned(), Follow::Nothing);
        return Ok(());
    };
    let nothing = || Patch {
        id: ChangeId::generate(),
        changes: Vec::new(),
    };
    record(
        shell,
        vec![Undo {
            thread: None,
            account: held.account,
            forward: nothing(),
            inverse: nothing(),
            remote: None,
            resend: Some(Resend {
                draft,
                at,
                pictures: super::life::pictures_queued(&client, draft),
            }),
        }],
        copy::toasts::SENDING_CANCELLED.to_owned(),
    );
    Ok(())
}

/// Undo of Cancel Sending: the draft is queued again for its time, sealed again as it asks.
/// `false`, and nothing changes, when it cannot be: its time has passed, or its key is locked.
pub async fn send_again(client: &Client, resend: Resend) -> bool {
    let secrets = mail_ui_kit::pgp::seams().secrets;
    super::life::queue_reminding(
        client,
        &secrets,
        mail_core::client::pgp::no_passphrase,
        resend.draft,
        // A time of its own: no grace is counted before it. The page that chose a picture size is
        // gone by now, so the size is the one the send was queued with.
        super::life::Going {
            leaves: Leaves::At(resend.at),
            grace: jiff::SignedDuration::ZERO,
            pictures: resend.pictures,
        },
        None,
        Timestamp::now(),
    )
    .await
    .is_ok()
}
