//! A window's part in ending the program ([`use_ending`]), and the question it asks while a
//! message has not left ([`AskBeforeQuitting`]).

use super::{Ending, Rank};
use crate::queued::ShowQueued;
use dioxus::prelude::*;
use mail_core::client::{Departure, Logged as _};
use mail_domain::DraftId;
use mail_ui_model::copy;
use std::rc::Rc;
use std::time::Duration;
use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::prelude::*;

/// How often a send being waited for is looked at.
const LOOK_EVERY: Duration = Duration::from_millis(500);
/// How many looks a send is given before it is taking long: half a minute.
const LOOKS: u32 = 60;

/// Take part in ending the program, from a window's root. `own` asks the window's own question
/// before it closes: it answers `true` when there is nothing to ask, and otherwise keeps what it
/// is handed and calls it once the person has given their changes up. The result goes to the
/// window's [`AskBeforeQuitting`].
pub fn use_ending(
    rank: Rank,
    own: impl Fn(Rc<dyn Fn()>) -> bool + 'static,
) -> Signal<Option<Vec<DraftId>>> {
    let ending = use_hook(try_consume_context::<Ending>);
    let key = use_hook(|| ending.as_ref().map(|ending| ending.register(rank)));
    let held = ending.clone().zip(key);
    let mut question = use_signal(|| None::<Vec<DraftId>>);
    use_drop({
        let held = held.clone();
        move || {
            if let Some((ending, key)) = held {
                ending.gone(key);
            }
        }
    });
    let window = ui_blitz::use_window_handle();
    ui_blitz::use_close_request({
        let held = held.clone();
        let window = window.clone();
        move || {
            let then: Rc<dyn Fn()> = Rc::new({
                let held = held.clone();
                let window = window.clone();
                move || {
                    let close = match &held {
                        Some((ending, key)) => {
                            ending.gave_up_changes();
                            if ending.quitting() {
                                ending.end();
                                false
                            } else {
                                ending.close_requested(*key)
                            }
                        }
                        None => true,
                    };
                    if close && let Some(window) = &window {
                        window.close();
                    }
                }
            });
            own(then)
                && held
                    .as_ref()
                    .is_none_or(|(ending, key)| ending.close_requested(*key))
        }
    });
    use_future(move || {
        let held = held.clone();
        let window = window.clone();
        async move {
            let Some((ending, key)) = held else {
                return;
            };
            let mut told = ending.told();
            loop {
                if ending.take(key) {
                    let waiting = ending.waiting().await;
                    if waiting.is_empty() {
                        ending.end();
                    } else {
                        question.set(Some(waiting));
                        if let Some(window) = &window {
                            window.focus_with_token(None);
                        }
                    }
                }
                if told.changed().await.is_err() {
                    return;
                }
            }
        }
    });
    question
}

/// "A message is still waiting to send", while `question` holds which.
#[component]
pub fn AskBeforeQuitting(question: Signal<Option<Vec<DraftId>>>) -> Element {
    match question() {
        Some(drafts) => rsx! { Question { question, drafts } },
        None => rsx! {},
    }
}

/// What the question knows of the messages it was asked about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    /// None has started to be sent: what is not sent now goes next time.
    Waiting,
    /// One is being sent: quitting may leave it sent or not.
    Underway,
    /// Send Now was pressed.
    SendingNow,
}

#[component]
fn Question(question: Signal<Option<Vec<DraftId>>>, drafts: Vec<DraftId>) -> Element {
    let ending = use_context::<Ending>();
    let show = try_use_context::<ShowQueued>();
    let mut shown = use_signal(|| Shown::Waiting);
    let count = drafts.len();
    // A send may start while the question is up, as its Undo wait ends.
    use_future({
        let (client, drafts) = (ending.0.client.clone(), drafts.clone());
        move || {
            let (client, drafts) = (client.clone(), drafts.clone());
            async move {
                loop {
                    let stand = client
                        .departures(&drafts)
                        .await
                        .or_log("looking at what waits");
                    if stand.is_some_and(|stand| stand.contains(&Departure::Sending)) {
                        if *shown.peek() == Shown::Waiting {
                            shown.set(Shown::Underway);
                        }
                        return;
                    }
                    base_machine::time::clock::sleep(LOOK_EVERY).await;
                }
            }
        }
    });
    let quit_anyway = {
        let ending = ending.clone();
        AlertButton::new(
            copy::controls::QUIT_ANYWAY,
            AlertRole::Normal,
            EventHandler::new(move |()| {
                let mut question = question;
                question.set(None);
                ending.end();
            }),
        )
    };
    let cancel = {
        let ending = ending.clone();
        AlertButton::new(
            copy::controls::CANCEL,
            AlertRole::Cancel,
            EventHandler::new(move |()| {
                let mut question = question;
                question.set(None);
                ending.stays();
            }),
        )
    };
    let send_now = AlertButton::new(
        copy::controls::SEND_NOW,
        AlertRole::Normal,
        EventHandler::new(move |()| {
            shown.set(Shown::SendingNow);
            let ending = ending.clone();
            let drafts = drafts.clone();
            spawn(send(ending, drafts, question, show));
        }),
    );
    let (title, buttons) = match shown() {
        Shown::SendingNow => (copy::status::SENDING.to_owned(), vec![quit_anyway, cancel]),
        Shown::Waiting | Shown::Underway => (
            copy::confirm::still_waiting(count),
            vec![send_now, quit_anyway, cancel],
        ),
    };
    let message = match shown() {
        Shown::Waiting => copy::confirm::still_waiting_goes_later(count),
        Shown::Underway | Shown::SendingNow => copy::confirm::still_waiting_on_its_way(count),
    };
    rsx! {
        Alert {
            title,
            message: Some(TextLine::from(message)),
            style: AlertStyle::Warning,
            buttons,
        }
    }
}

/// Send `drafts` now, and end the program once all have left. One that fails or takes long ends
/// neither: the question closes, and the pill says how that send stands.
async fn send(
    ending: Ending,
    drafts: Vec<DraftId>,
    mut question: Signal<Option<Vec<DraftId>>>,
    show: Option<ShowQueued>,
) {
    let client = ending.0.client.clone();
    let hastened = client
        .leave_now(&drafts, jiff::Timestamp::now())
        .await
        .or_log("sending what waits")
        .is_some();
    let mut held = drafts.first().copied();
    if hastened {
        if let (Some(show), Some(draft)) = (show, held) {
            show.show(draft);
        }
        for _ in 0..LOOKS {
            base_machine::time::clock::sleep(LOOK_EVERY).await;
            let Some(stand) = client
                .departures(&drafts)
                .await
                .or_log("looking at what is being sent")
            else {
                break;
            };
            if stand.iter().all(|one| *one == Departure::Left) {
                question.set(None);
                ending.end();
                return;
            }
            let at = |wanted| stand.iter().position(|one| *one == wanted);
            held = at(Departure::Stuck)
                .or_else(|| at(Departure::Sending))
                .or_else(|| at(Departure::Due))
                .and_then(|n| drafts.get(n).copied());
            if at(Departure::Stuck).is_some() {
                break;
            }
        }
    }
    if let (Some(show), Some(draft)) = (show, held) {
        show.show(draft);
    }
    ending.stays();
    question.set(None);
}
