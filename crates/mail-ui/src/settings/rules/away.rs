//! The vacation reply, Settings' Vacation Reply page: what `mailo vacation on|off` keeps, from
//! fields.
//!
//! Kept here, run by the server: keeping it puts the account's script on its server, as `mailo
//! sieve push` does, or sets the reply a JMAP or Graph server keeps itself
//! (`rules::server::away_server`). A server that keeps none cannot send one, and this client does
//! not send one itself (`rules::server` says why), so on those accounts there is the reason and
//! no form.

use crate::settings::css;
use crate::settings::field::leave_field;
use crate::settings::unsaved::{Edits, use_unsaved};
use dioxus::prelude::*;
use mail_core::client::Client;
use mail_domain::{DateRange, Vacation};
use mail_logic::rules::server::{Owed, ServerCopy};
use mail_logic::when::HourCycle;
use tokio::sync::oneshot;
use ui_components::components::fields::field_row::FieldRow;
use ui_components::components::fields::text_field_model::FieldRows;
use ui_components::prelude::*;

use super::Said;
use super::server::{configured, reach_away};
use mail_ui_kit::common::Problem;
use mail_ui_kit::common::classed;
use mail_ui_kit::data::AccountRow;
use mail_ui_kit::menus::when_words;
use mail_ui_kit::press::{available, on_primary};
use mail_ui_kit::remedy::plainly;
use mail_ui_kit::vacation_mark::NotTakenMark;
use mail_ui_kit::widgets::when_picker::{Picks, WhenButton};
use mail_ui_model::copy;

/// Whether the reply is wanted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    Off,
    On,
}

/// The form, as typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Away {
    pub reply: Reply,
    pub subject: String,
    pub body: String,
    /// When it starts and stops; without one, now and when it is turned off.
    pub during: DateRange,
    /// The addresses it answers mail for, separated by commas or spaces.
    pub addresses: String,
    /// `:days`, kept from the reply already there.
    pub days: u16,
}

/// The form for `row`: its reply as kept, or an empty one that answers for its addresses.
pub async fn load(client: &Client, row: &AccountRow, now: jiff::Timestamp) -> Away {
    // A reply that cannot be read is shown as none kept: the form starts empty.
    match client
        .stored()
        .vacation(row.id.clone())
        .await
        .ok()
        .flatten()
    {
        Some(kept) => Away {
            reply: Reply::On,
            subject: kept.subject,
            body: kept.body,
            during: kept.during,
            addresses: kept.addresses.join(", "),
            days: kept.days,
        },
        None => {
            let fresh = mail_core::client::rules::server::vacation_for(
                &configured(client, row, now).await,
                "",
                "",
                Vacation::DEFAULT_DAYS,
                DateRange::default(),
            );
            Away {
                reply: Reply::Off,
                subject: String::new(),
                body: String::new(),
                during: DateRange::default(),
                addresses: fresh.addresses.join(", "),
                days: fresh.days,
            }
        }
    }
}

/// What `row`'s server is owed of its reply: kept here, on or off, and not taken.
async fn owed(client: &Client, row: &AccountRow) -> Option<Owed> {
    client
        .stored()
        .server_owed(row.id.clone(), ServerCopy::Reply)
        .await
        // One that cannot be read is not known to be owed to the server.
        .unwrap_or_default()
}

/// Keep what the form says on `row`, returning what the page says of it.
pub async fn save(
    client: &Client,
    row: &AccountRow,
    away: &Away,
    now: jiff::Timestamp,
    zone: &jiff::tz::TimeZone,
    clock: HourCycle,
) -> Result<String, String> {
    // Refused before anything is kept, as `vacation on` refuses: a reply nobody will send is
    // worse than none, because the user believes it is going out.
    reach_away(&row.plan)?;
    if away.reply == Reply::Off {
        client
            .stored()
            .put_vacation(row.id.clone(), None, now)
            .await
            .map_err(|why| plainly(copy::errors::NOT_KEPT_HERE, why))?;
        return Ok(copy::toasts::VACATION_OFF.to_owned());
    }
    if away.subject.trim().is_empty() {
        return Err(copy::errors::REPLY_NEEDS_SUBJECT.to_owned());
    }
    if away.body.trim().is_empty() {
        return Err(copy::errors::REPLY_NEEDS_BODY.to_owned());
    }
    let during = away.during.clone();
    if let Some(end) = during.to {
        if end <= now {
            return Err(copy::errors::until_passed(&when_words(
                end, now, zone, clock,
            )));
        }
        if during.from.is_some_and(|start| end <= start) {
            return Err(copy::errors::UNTIL_BEFORE_FROM.to_owned());
        }
    }
    let addresses = addresses(&away.addresses)?;
    let reply = Vacation {
        addresses,
        ..mail_core::client::rules::server::vacation_for(
            &configured(client, row, now).await,
            away.subject.trim(),
            &away.body,
            away.days,
            during,
        )
    };
    client
        .stored()
        .put_vacation(row.id.clone(), Some(&reply), now)
        .await
        .map_err(|why| plainly(copy::errors::NOT_KEPT_HERE, why))?;
    Ok(copy::toasts::vacation_saved(
        &reply.subject,
        &span(&reply.during, now, zone, clock),
    ))
}

/// The addresses typed, lowercased, each one an address.
fn addresses(typed: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for word in typed.split(|c: char| c == ',' || c.is_whitespace()) {
        let word = word.trim();
        if word.is_empty() {
            continue;
        }
        if !word.contains('@') || word.starts_with('@') || word.ends_with('@') {
            return Err(copy::errors::not_an_address(word));
        }
        let address = word.to_lowercase();
        if !out.contains(&address) {
            out.push(address);
        }
    }
    if out.is_empty() {
        return Err(copy::errors::ADD_AN_ADDRESS.to_owned());
    }
    Ok(out)
}

/// When a reply runs, in words.
fn span(
    during: &DateRange,
    now: jiff::Timestamp,
    zone: &jiff::tz::TimeZone,
    clock: HourCycle,
) -> String {
    let at = |t: jiff::Timestamp| when_words(t, now, zone, clock);
    copy::status::vacation::runs(during.from.map(at).as_deref(), during.to.map(at).as_deref())
}

/// The vacation reply's page: a switch, which says how a kept reply stands, over the reply's
/// fields and Keep Reply, greyed while it is off.
/// Turned off, it is kept off at once; turned on, it is kept when Keep Reply is pressed, since a
/// reply needs its words first. Either is put on the server.
/// One that could not be kept is said in a dialog.
#[component]
pub fn AwayPage(row: AccountRow, keep: Callback<Keeping>) -> Element {
    let loaded = use_resource({
        let row = row.clone();
        move || {
            let row = row.clone();
            let client = mail_ui_kit::live::client();
            async move { load(&client, &row, jiff::Timestamp::now()).await }
        }
    });
    // Nothing is drawn until the reply as kept is read.
    let Some(first) = loaded.read().clone() else {
        return rsx! {};
    };
    rsx! { AwayForm { row, keep, first } }
}

/// A form to keep, from [`AwayForm`] to the page that keeps it ([`keep`]).
#[derive(Debug)]
pub struct Keeping {
    pub row: AccountRow,
    form: Away,
    hours: HourCycle,
    /// Hears whether it was kept, if the form is still there.
    heard: oneshot::Sender<Result<(), String>>,
}

/// Keep what a form says and put it on the server, in a task of the scope this is called in: the
/// page's, so that turning to another account cuts neither short. The form hears how it went; a
/// failure is `said` by the page when the form is gone.
pub fn keep(keeping: Keeping, pushed: Callback<AccountRow>, mut said: Said) {
    let Keeping {
        row,
        form,
        hours,
        heard,
    } = keeping;
    spawn(async move {
        let client = mail_ui_kit::live::client();
        let (now, zone) = (jiff::Timestamp::now(), jiff::tz::TimeZone::system());
        let done = save(&client, &row, &form, now, &zone, hours).await;
        // Switching off says nothing to a server that was never told: a reply set elsewhere
        // stays, as `mailo vacation off` leaves it.
        if done.is_ok() && owed(&client, &row).await.is_some() {
            pushed.call(row);
        }
        if let Err(Err(why)) = heard.send(done.map(|_| ())) {
            said.set(Some(Err(why)));
        }
    });
}

/// [`AwayPage`] once the reply as kept is read: the form starts as `first`.
#[component]
fn AwayForm(row: AccountRow, keep: Callback<Keeping>, first: Away) -> Element {
    let mut refused = use_signal(|| None::<String>);
    // The reply as last kept: what leaving would fall back to.
    let mut kept = use_signal({
        let first = first.clone();
        move || first
    });
    let mut away = use_signal(move || first);
    use_unsaved(move || match *away.peek() == *kept.peek() {
        true => Edits::Kept,
        false => Edits::Unsaved,
    });
    let hours = mail_ui_kit::clock::hours();
    let keep_form = use_callback(move |row: AccountRow| {
        let form = away.peek().clone();
        let (heard, hears) = oneshot::channel();
        keep.call(Keeping {
            row,
            form: form.clone(),
            hours,
            heard,
        });
        spawn(async move {
            match hears.await {
                Ok(Ok(())) => {
                    refused.set(None);
                    kept.set(form);
                }
                Ok(Err(why)) => refused.set(Some(why)),
                // The page went, and this form with it.
                Err(_) => {}
            }
        });
    });
    let unsent = use_resource({
        let row = row.clone();
        move || {
            let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::RULES);
            let row = row.clone();
            let client = mail_ui_kit::live::client();
            async move { owed(&client, &row).await }
        }
    });
    // An account whose server takes no vacation reply has its switch, greyed: there is nothing
    // to turn on.
    let server = reach_away(&row.plan);
    if server.is_err() {
        return rsx! {
            Form {
                FormSection {
                    FieldRow { label: copy::fields::VACATION_REPLY,
                        Toggle {
                            label: copy::fields::VACATION_REPLY.to_owned(),
                            value: Check::Off,
                            availability: Availability::Disabled,
                            onchange: |_| {},
                        }
                    }
                }
            }
        };
    }
    let (asks_subject, asks_addresses) = server.as_ref().map_or((true, true), fields_for);
    // Exchange is asked to answer strangers not at all (`mail_proto::automatic_replies`).
    let outside = (server == Ok(mail_core::client::rules::server::AwayServer::Graph))
        .then_some(copy::help::AWAY_OUTSIDE_CONTACTS);
    let now = jiff::Timestamp::now();
    let form = away();
    let on = form.reply == Reply::On;
    let said = move |at: jiff::Timestamp| when_words(at, now, &jiff::tz::TimeZone::system(), hours);
    // Off, the reply is there to be read, greyed.
    let fields = available(on);
    let DateRange { from, to } = form.during.clone();
    let kept_row = row.clone();
    let off = row.clone();
    // What the server is owed, and why it has not taken it once it has been asked.
    let owing = unsent().flatten();
    let not_taken = owing
        .as_ref()
        .and_then(|owed| owed.refused.as_ref())
        .map(copy::status::server_refused);
    let line = match kept().reply {
        Reply::Off => owing
            .is_some()
            .then(|| copy::status::replying::OFF_NOT_SENT.to_owned()),
        Reply::On if not_taken.is_some() => Some(copy::status::replying::ON_NOT_SENT.to_owned()),
        Reply::On => stands(&kept(), now, said),
    };
    rsx! {
        Form {
        FormSection {
            FieldRow {
                label: copy::fields::VACATION_REPLY,
                help: line.map(TextLine::from),
                if let Some(why) = not_taken {
                    NotTakenMark { why }
                }
                Toggle {
                    label: copy::fields::VACATION_REPLY.to_owned(),
                    value: if on { Check::On } else { Check::Off },
                    onchange: move |_| {
                        if on {
                            away.write().reply = Reply::Off;
                            keep_form.call(off.clone());
                        } else {
                            away.write().reply = Reply::On;
                            refused.set(None);
                        }
                    },
                }
            }
        }
            FormSection {
                if asks_subject {
                    FieldRow { label: copy::fields::SUBJECT,
                        TextField {
                            label: copy::fields::SUBJECT.to_owned(),
                            value: form.subject.clone(),
                            placeholder: copy::fields::AWAY_SUBJECT_EXAMPLE.to_owned(),
                            availability: fields,
                            common: classed(css::rules_field),
                            onkey: leave_field,
                            oninput: move |value: String| away.write().subject = value,
                        }
                    }
                }
                FieldRow { label: copy::fields::REPLY,
                    help: outside.map(TextLine::from),
                    TextField {
                        label: copy::fields::REPLY_BODY.to_owned(),
                        kind: FieldKind::Multiline,
                        rows: FieldRows::Four,
                        value: form.body.clone(),
                        placeholder: copy::fields::REPLY_TEXT.to_owned(),
                        availability: fields,
                        common: classed(css::rules_field),
                        onkey: leave_field,
                            oninput: move |value: String| away.write().body = value,
                    }
                }
                if asks_addresses {
                    FieldRow { label: copy::fields::ANSWERS_MAIL_TO,
                        TextField {
                            label: copy::fields::ANSWERS_MAIL_TO.to_owned(),
                            value: form.addresses.clone(),
                            placeholder: "you@example.com".to_owned(),
                            availability: fields,
                            common: classed(css::rules_field),
                            onkey: leave_field,
                            oninput: move |value: String| away.write().addresses = value,
                        }
                    }
                }
            }
            FormSection {
                FieldRow { label: copy::fields::FROM,
                    WhenButton {
                        label: copy::fields::FROM,
                        value: from,
                        shown: from.map_or_else(|| copy::fields::FROM_NOW.to_owned(), said),
                        availability: fields,
                        picks: Picks::Any,
                        on_chosen: move |at| away.write().during.from = Some(at),
                        on_clear: move |()| away.write().during.from = None,
                    }
                }
                FieldRow { label: copy::fields::UNTIL,
                    WhenButton {
                        label: copy::fields::UNTIL,
                        value: to,
                        availability: fields,
                        shown: to.map_or_else(|| copy::fields::UNTIL_OFF.to_owned(), said),
                        on_chosen: move |at| away.write().during.to = Some(at),
                        on_clear: move |()| away.write().during.to = None,
                    }
                }
            }
            // Keep Reply stands alone under the groups, at their end, as a Space's Create Space
            // does.
            div { class: css::acct_actions,
                    Button {
                        label: copy::controls::KEEP_REPLY.to_owned(),
                        availability: fields,
                        onclick: on_primary(move || keep_form.call(kept_row.clone())),
                    }
                }
            }
        if let Some(why) = refused() {
            Problem { title: copy::titles::NOT_SAVED, why, onclose: move |()| refused.set(None) }
        }
    }
}

/// How `kept` stands at `now`, as its switch says it; nothing for a reply that is off.
fn stands(
    kept: &Away,
    now: jiff::Timestamp,
    said: impl Fn(jiff::Timestamp) -> String,
) -> Option<String> {
    use copy::status::replying;
    if kept.reply == Reply::Off {
        return None;
    }
    Some(match (kept.during.from, kept.during.to) {
        (_, Some(to)) if to <= now => replying::ended(&said(to)),
        (Some(from), _) if from > now => replying::starts(&said(from)),
        (_, Some(to)) => replying::until(&said(to)),
        (_, None) => replying::UNTIL_OFF.to_owned(),
    })
}

/// Which fields a server uses of the reply: its Subject and the addresses it answers for. A
/// Sieve script uses both, JMAP's `VacationResponse` a subject but no addresses, and Exchange's
/// automatic replies neither.
fn fields_for(server: &mail_core::client::rules::server::AwayServer) -> (bool, bool) {
    use mail_core::client::rules::server::AwayServer;
    match server {
        AwayServer::Sieve => (true, true),
        AwayServer::Jmap => (true, false),
        AwayServer::Graph => (false, false),
    }
}
