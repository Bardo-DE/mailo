//! Send later, in the window: what Send ▾ › Send Later and the Sends row choose means to the
//! outbox, the "Pick a Time…" field, and the list of messages waiting for their time.
//!
//! The times are the snooze menu's: a typed phrase goes through [`mail_logic::snooze::snooze_until`],
//! and every time is written by [`when_words`], so "Tomorrow 08:00" reads the same everywhere.

use mail_ui_kit::style as shared;
use ui_components::base::geometry::placement::{Align, Side};
use ui_components::components::fields::text_field_model::Invalid;
use ui_components::host::measure::MountedRef;
use ui_components::motion::detail::stamp::EventStamp;
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::root::pass_through::ExtraClass;

use dioxus::prelude::*;
use jiff::{Timestamp, tz::TimeZone};
use mail_core::client::Client;
use mail_domain::{ChangeId, Draft, DraftId, Patch, SendState};
use mail_logic::undo::{Resend, Undo};
use mail_logic::when::HourCycle;

use super::desk::{Desk, refusal};
use super::page::{Float, Page, When};
use mail_core::client::compose::Leaves;
use mail_ui_kit::menu::{MenuKey, menu_key};
use mail_ui_kit::menus::{when_in_sentence, when_words};
use mail_ui_kit::motion::{Follow, record, tell};
use mail_ui_kit::space::Scope;
use mail_ui_kit::view::Shell;
use mail_ui_model::copy;

/// The Sends menu's key for "Pick a Time…".
pub const PICK_KEY: &str = "at";
/// And what it says.
pub(crate) const PICK_LABEL: &str = "Pick a Time…";

/// What the example phrases are, where the field has nothing to go on.
const TRY: &str = "Type a time, like tomorrow 9";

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

/// The time a phrase typed into "Pick a time…" names, if it is one still to come.
pub fn pick_time(
    typed: &str,
    now: Timestamp,
    zone: &TimeZone,
    clock: HourCycle,
) -> Result<Timestamp, String> {
    if typed.trim().is_empty() {
        return Err(TRY.to_owned());
    }
    let at = mail_logic::snooze::snooze_until(typed, now, zone)?;
    if at <= now {
        return Err(passed(at, now, zone, clock));
    }
    Ok(at)
}

fn passed(at: Timestamp, now: Timestamp, zone: &TimeZone, clock: HourCycle) -> String {
    format!(
        "{} has passed. Pick a later time, or send it now.",
        when_words(at, now, zone, clock)
    )
}

/// Enter in the field: the typed time becomes the Sends row's choice. Refused, the field stays
/// open with its reason under it.
pub fn choose_time(
    page: &mut Page,
    now: Timestamp,
    zone: &TimeZone,
    clock: HourCycle,
) -> Result<Timestamp, String> {
    let Float::PickTime(typed) = &page.float else {
        return Err(TRY.to_owned());
    };
    let at = pick_time(typed, now, zone, clock)?;
    page.when = When::At(at);
    page.float = Float::Closed;
    page.touch();
    Ok(at)
}

/// "Pick a Time…": a popover hung from `anchor` (Send ▾, or the Sends row's value) with the field,
/// and under it the time it reads or why it reads none. Esc or a click away closes it and leaves
/// the choice as it was.
#[component]
pub fn PickTime(page: Signal<Page>, anchor: Option<MountedRef>) -> Element {
    let Float::PickTime(typed) = page.read().float.clone() else {
        return rsx! {};
    };
    let now = Timestamp::now();
    let hours = mail_ui_kit::clock::hours();
    let reading = pick_time(&typed, now, &jiff::tz::TimeZone::system(), hours);
    // What it reads is help under the field; a phrase it cannot read is the field's own refusal.
    let (validity, says) = match &reading {
        Ok(at) => (
            Validity::Valid,
            Some(format!(
                "Leaves {}",
                when_in_sentence(*at, now, &jiff::tz::TimeZone::system(), hours)
            )),
        ),
        Err(why) if typed.trim().is_empty() => (Validity::Valid, Some(why.clone())),
        Err(why) => (
            Validity::Invalid(Invalid {
                message: why.clone().into(),
                stamp: EventStamp(u32::try_from(typed.len()).unwrap_or(0)),
            }),
            None,
        ),
    };
    rsx! {
        Popover {
            anchor: mail_ui_kit::menu::anchor_at(anchor),
            placement: Placement::new(Side::Bottom, Align::Start),
            gap: Px(4.0),
            arrow: false,
            onclose: move |()| page.write().float = Float::Closed,
            div {
                class: shared::popover_form,
    "data-ask": "time",
                onkeydown: move |event: KeyboardEvent| {
                    match menu_key(&event.key().to_string()) {
                        Some(MenuKey::Enter) => {
                            event.prevent_default();
                            #[expect(
                                clippy::let_underscore_must_use,
                                reason = "a refusal leaves the field open, which shows its reason"
                            )]
                            let _ = choose_time(&mut page.write(), Timestamp::now(), &jiff::tz::TimeZone::system(), hours);
                        }
                        Some(MenuKey::Escape) => {
                            event.stop_propagation();
                            page.write().float = Float::Closed;
                        }
                        _ => {}
                    }
                },
                TextField {
                    label: "Send at".to_owned(),
                    placeholder: "tomorrow 9".to_owned(),
                    value: typed.clone(),
                    validity,
                    help: says.map(TextLine::from),
                    focus: FieldFocus::OnMount,
                    oninput: move |value: String| page.write().float = Float::PickTime(value),
                    common: Common { extra_class: ExtraClass::parse(shared::pick_field).ok(), ..Common::default() },
                }
            }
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

/// The accounts of `shell` that send, among those `scope` shows: whose drafts Scheduled lists.
pub fn sending_in(
    sending: &[(String, mail_domain::AccountId)],
    scope: &Scope,
) -> Vec<mail_domain::AccountId> {
    sending
        .iter()
        .filter(|(_, account)| scope.shows(account.clone()))
        .map(|(_, account)| account.clone())
        .collect()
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
        SendState::Queued => None,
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
