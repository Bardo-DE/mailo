//! Finding and reading: search, a conversation's text, and a conversation's preview.

use super::{Provider, failed, outcome};
use crate::intents::wire::{
    AppRefusal, EntityId, EntityRef, Hit, Invocation, Label, Labelled, Outcome, Output, Preview,
    Snip, Target,
};
use jiff::tz::TimeZone;
use mail_core::Store;
use mail_domain::app::DESKTOP_ID;
use mail_domain::{Address, Message, ThreadId, ThreadSummary};
use mail_logic::when::{HourCycle, Stamp, stamp};
use mail_ui_model::ask;

/// The most a search answers with.
const LIMIT: usize = 25;
/// The most a read answers with, in characters: the limit the manifest declares for it.
const READ: usize = 20_000;
/// The Space labels are private to when the call names none (a search, a preview).
const SPACE: &str = "desktop";

fn thread_id(thread: ThreadId) -> EntityId {
    EntityId {
        app: DESKTOP_ID.to_owned(),
        kind: "mail.thread".to_owned(),
        key: thread.to_string(),
    }
}

/// Somebody's name, or their address when they gave none.
fn who(address: Option<&Address>) -> String {
    address.map_or_else(
        || mail_ui_model::copy::empty::NO_SENDER.to_owned(),
        |address| address.shown().to_owned(),
    )
}

fn third_party(value: String, space: &str) -> Labelled<String> {
    Labelled {
        value,
        label: Label::mail(space),
    }
}

fn entity_of(summary: &ThreadSummary, space: &str, hours: HourCycle) -> EntityRef {
    EntityRef {
        id: thread_id(summary.id),
        title: third_party(summary.subject.clone(), space),
        subtitle: third_party(
            format!(
                "{}, {}",
                who(summary.from.as_ref()),
                stamp(summary.last_date, &TimeZone::system(), Stamp::Full, hours)
            ),
            space,
        ),
    }
}

impl Provider {
    /// The conversations `text` finds, in mailo's own search language: the top results first,
    /// then the rest, newest first.
    async fn found(&self, text: &str) -> Result<Vec<ThreadSummary>, AppRefusal> {
        let mut read = self.store.read().await.map_err(failed)?;
        let labels = mail_core::query::known_labels(&mut read).await;
        let named = mail_logic::query::named(&labels);
        let searched = mail_logic::search::search_list(
            text,
            &mut mail_core::search::StoreSource(&mut read),
            &mail_logic::search::Affinity::default(),
            &TimeZone::system(),
            &named,
            mail_logic::search::first(LIMIT.saturating_add(mail_logic::search::TOP_LIMIT)),
            self.clock.now(),
        )
        .await
        .map_err(failed)?;
        let top: Vec<ThreadSummary> = searched.top.into_iter().map(|(found, _)| found).collect();
        let rest: Vec<ThreadSummary> = searched
            .rows
            .into_iter()
            .filter(|row| !top.iter().any(|hit| hit.id == row.id))
            .collect();
        Ok(top.into_iter().chain(rest).take(LIMIT).collect())
    }

    /// `Search`: the live search of a kind mailo does not index.
    pub(super) async fn search_hits(&self, text: &str) -> Vec<Hit> {
        self.found(text)
            .await
            // A search that fails answers with no hits, as a search of nothing does.
            .unwrap_or_default()
            .iter()
            .map(|summary| Hit {
                entity: entity_of(summary, SPACE, self.hours),
                why: None,
            })
            .collect()
    }

    /// The action: the same search, answered as the ids found.
    pub(super) async fn search_action(
        &self,
        invocation: &Invocation,
    ) -> Result<Outcome, AppRefusal> {
        let query = invocation.text("query").ok_or(AppRefusal::NeedsParam {
            param: "query".to_owned(),
            options: Vec::new(),
        })?;
        let ids: Vec<EntityId> = self
            .found(query)
            .await?
            .iter()
            .map(|summary| thread_id(summary.id))
            .collect();
        let said = match ids.len() {
            0 => "Nothing found".to_owned(),
            1 => "Found 1 conversation".to_owned(),
            n => format!("Found {n} conversations"),
        };
        let found = Labelled {
            value: Output::Entities(ids),
            label: Label::own(DESKTOP_ID),
        };
        Ok(outcome(Some(said), None, Some(found)))
    }

    /// A conversation's messages as text, oldest first, as many as fit.
    pub(super) async fn read(&self, invocation: &Invocation) -> Result<Outcome, AppRefusal> {
        let Target::Entities(named) = &invocation.target else {
            return Err(AppRefusal::Unsupported);
        };
        let [id] = named.as_slice() else {
            return Err(AppRefusal::Unsupported);
        };
        let (thread, _) = self.loaded(id).await?;
        let text: String = thread_text(&self.store, &thread, self.hours)
            .await
            .chars()
            .take(READ)
            .collect();
        let read = Labelled {
            value: Output::Text(text),
            label: Label::mail(&invocation.space),
        };
        Ok(outcome(None, None, Some(read)))
    }

    /// `mail.thread.open`: show the conversation in mailo's window. The launcher's Enter on a
    /// mail hit; it answers nothing, the window is the answer.
    pub(super) async fn open(&self, invocation: &Invocation) -> Result<Outcome, AppRefusal> {
        let Target::Entities(named) = &invocation.target else {
            return Err(AppRefusal::Unsupported);
        };
        let [id] = named.as_slice() else {
            return Err(AppRefusal::Unsupported);
        };
        let (_, thread) = self.loaded(id).await?;
        let showing = (self.opener.0)(&ask::Thread(thread), invocation.activation.as_deref());
        showing.await.map_err(AppRefusal::Failed)?;
        Ok(outcome(None, None, None))
    }

    /// The thread an entity names, with its messages, or why not.
    async fn loaded(&self, id: &EntityId) -> Result<(mail_domain::Thread, ThreadId), AppRefusal> {
        let thread = match (id.kind.as_str(), id.key.parse()) {
            ("mail.thread", Ok(key)) => ThreadId::from_uuid(key),
            _ => return Err(AppRefusal::NotFound(id.clone())),
        };
        let mut read = self.store.read().await.map_err(failed)?;
        mail_core::read::thread(&mut read, thread)
            .await
            .map_err(failed)?
            .map(|loaded| (loaded, thread))
            .ok_or_else(|| AppRefusal::NotFound(id.clone()))
    }

    /// What `Preview` shows for a conversation: its subject and its newest messages.
    pub(super) async fn preview_of(&self, id: &EntityId) -> Preview {
        let Ok((thread, _)) = self.loaded(id).await else {
            return Preview::None;
        };
        let newest: Vec<Message> =
            messages_of(&self.store, thread.messages.iter().rev().take(5).copied()).await;
        Preview::Thread {
            subject: third_party(thread.summary.subject.clone(), SPACE),
            messages: newest
                .iter()
                .rev()
                .map(|message| Snip {
                    from: third_party(who(message.from.as_ref()), SPACE),
                    snippet: third_party(
                        message
                            .body
                            .text()
                            .unwrap_or("(body not fetched yet)")
                            .chars()
                            .take(200)
                            .collect(),
                        SPACE,
                    ),
                    at: message.date.as_second(),
                })
                .collect(),
        }
    }
}

/// The messages `ids` name, in their order; one that cannot be read is left out.
async fn messages_of(
    store: &Store,
    ids: impl IntoIterator<Item = mail_domain::MessageId>,
) -> Vec<Message> {
    let Ok(mut read) = store.read().await else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for id in ids {
        if let Ok(Some(message)) = mail_core::read::message(&mut read, id).await {
            found.push(message);
        }
    }
    found
}

/// The messages of `thread` as one text: who, when, then the words.
async fn thread_text(store: &Store, thread: &mail_domain::Thread, hours: HourCycle) -> String {
    let heading = format!("{}\n", thread.summary.subject);
    messages_of(store, thread.messages.iter().copied())
        .await
        .iter()
        .fold(heading, |mut out, message| {
            let sender = match &message.from {
                Some(from) => format!("{} <{}>", from.name.as_deref().unwrap_or(""), from.email),
                None => mail_ui_model::copy::empty::NO_SENDER.to_owned(),
            };
            out.push_str(&format!(
                "\n--- {}  {}\n{}\n",
                sender,
                stamp(message.date, &TimeZone::system(), Stamp::Full, hours),
                message
                    .body
                    .text()
                    .map_or("(body not fetched yet)", str::trim_end),
            ));
            out
        })
}
