//! Writing mail: a draft, a message sent, conversations forwarded.
//!
//! A draft is saved and sent by nobody, so making one is a write that can be taken back (the
//! draft is discarded). A send or a forward is outbound: mailo queues it as it queues one from the
//! window, and the person can take it back to a draft until the outbox has delivered it.
//!
//! What a preview shows of an argument carries the argument's label on: a recipient an agent
//! lifted from a message is drawn as somebody else's words on the confirmation sheet, not as
//! mailo's.

use super::{Provider, failed, outcome, threads::threads_of, token::Token};
use crate::intents::wire::{
    AppRefusal, EntityId, Invocation, Label, Labelled, Outcome, Output, Preview, UndoFault,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use mail_core::compose;
use mail_core::{CoreError, Logged, Store};
use mail_domain::AccountId;
use mail_domain::app::DESKTOP_ID;
use mail_domain::{Address, Draft, DraftId, MessageId, SendState};

/// The addresses in `text` (a comma-separated list, as a person types it), or why not.
fn addresses(text: Option<&str>) -> Result<Vec<Address>, AppRefusal> {
    compose::addresses::parse_addresses(text.unwrap_or_default())
        .map_err(|why| AppRefusal::Failed(why.to_string()))
}

/// An address as a person reads it.
fn shown(address: &Address) -> String {
    mail_logic::compose::addresses::join_addresses(std::slice::from_ref(address))
}

/// A draft of `to`, kept: a transaction of its own.
async fn made(
    store: &Store,
    account: AccountId,
    to: &[Address],
    subject: &str,
    body: &str,
    now: Timestamp,
) -> Result<Draft, CoreError> {
    let mut write = store.write().await?;
    let draft = compose::draft_new(&mut write, account, to, subject, body, now).await?;
    write.commit().await?;
    Ok(draft)
}

/// A forward of `message` to `to`, kept as a draft: a transaction of its own.
async fn forward_kept(
    store: &Store,
    message: MessageId,
    to: &Address,
    now: Timestamp,
) -> Result<Draft, CoreError> {
    let mut write = store.write().await?;
    let draft =
        compose::draft_forward(&mut write, message, std::slice::from_ref(to), "", now).await?;
    write.commit().await?;
    Ok(draft)
}

/// Discard `draft`, and the subject it had: a transaction of its own.
async fn discarded(store: &Store, draft: DraftId) -> Result<String, CoreError> {
    let mut write = store.write().await?;
    let subject = compose::discard(&mut write, draft).await?;
    write.commit().await?;
    Ok(subject)
}

/// Take the queued message `draft` back to a draft: a transaction of its own.
async fn unsent(store: &Store, draft: DraftId, now: Timestamp) -> Result<Draft, CoreError> {
    let mut write = store.write().await?;
    let back = compose::unsend(&mut write, draft, now).await?;
    write.commit().await?;
    Ok(back)
}

impl Provider {
    /// Discard a draft this process made and could not use, saying in the log when it cannot.
    async fn drop_draft(&self, draft: DraftId) {
        discarded(&self.store, draft)
            .await
            .or_log("discarding the draft");
    }

    /// The account a message leaves from: the one the caller named, or the only one there is.
    async fn sender(&self, invocation: &Invocation) -> Result<AccountId, AppRefusal> {
        let wanted = invocation.text("from");
        let mut read = self.store.read().await.map_err(failed)?;
        if wanted.is_none() && compose::sending_accounts(&mut read).await.len() > 1 {
            return Err(AppRefusal::NeedsParam {
                param: "from".to_owned(),
                options: Vec::new(),
            });
        }
        compose::account_for(&mut read, wanted)
            .await
            .map_err(failed)
    }

    /// Save a draft with what the caller gave: `to`, `subject` and `body`, any of them.
    pub(super) async fn create_draft(
        &self,
        invocation: &Invocation,
    ) -> Result<Outcome, AppRefusal> {
        let to = addresses(invocation.text("to"))?;
        let draft = made(
            &self.store,
            self.sender(invocation).await?,
            &to,
            invocation.text("subject").unwrap_or_default(),
            invocation.text("body").unwrap_or_default(),
            self.clock.now(),
        )
        .await
        .map_err(failed)?;
        let id = EntityId {
            app: DESKTOP_ID.to_owned(),
            kind: "mail.draft".to_owned(),
            key: draft.id.to_string(),
        };
        let created = Labelled {
            value: Output::Entities(vec![id]),
            label: Label::own(DESKTOP_ID),
        };
        Ok(outcome(
            Some("Draft saved".to_owned()),
            Some(Token::Discard(draft.id)),
            Some(created),
        ))
    }

    /// Make a message of what the caller gave and queue it for delivery. A message that cannot be
    /// queued leaves no draft behind.
    pub(super) async fn send(&self, invocation: &Invocation) -> Result<Outcome, AppRefusal> {
        let to = addresses(invocation.text("to"))?;
        if to.is_empty() {
            return Err(missing("to"));
        }
        let body = invocation.text("body").ok_or_else(|| missing("body"))?;
        let draft = made(
            &self.store,
            self.sender(invocation).await?,
            &to,
            invocation.text("subject").unwrap_or_default(),
            body,
            self.clock.now(),
        )
        .await
        .map_err(failed)?;
        let queued = compose::send_with(
            &self.store,
            &self.secrets,
            &mail_logic::protection::no_passphrase,
            draft.id,
            self.clock.now(),
        )
        .await;
        if let Err(why) = queued {
            self.drop_draft(draft.id).await;
            return Err(failed(why));
        }
        Ok(outcome(
            Some("Queued for delivery".to_owned()),
            Some(Token::Unsend(vec![draft.id])),
            None,
        ))
    }

    /// What `send` would send, for the person to read before it does, each part under the
    /// label its argument came with.
    pub(super) fn preview_send(&self, invocation: &Invocation) -> Result<Preview, AppRefusal> {
        let said = |param: &str, value: String| Labelled {
            value,
            label: invocation
                .label(param)
                .cloned()
                .unwrap_or_else(|| Label::own(DESKTOP_ID)),
        };
        Ok(Preview::Message {
            to: addresses(invocation.text("to"))?
                .iter()
                .map(|address| said("to", shown(address)))
                .collect(),
            subject: said(
                "subject",
                invocation.text("subject").unwrap_or_default().to_owned(),
            ),
            body: said(
                "body",
                invocation.text("body").unwrap_or_default().to_owned(),
            ),
        })
    }

    /// The newest message of every conversation a forward names, and the contact it goes to, or
    /// why not. Asked of every one before anything is made.
    async fn forwarding(
        &self,
        invocation: &Invocation,
    ) -> Result<(Vec<MessageId>, Labelled<Address>), AppRefusal> {
        let to = invocation.entity("to").ok_or_else(|| missing("to"))?;
        // Who it goes to is the address book's, and which of them was the caller's choice: the
        // label is both.
        let to = Labelled {
            value: self.contact_address(to).await?,
            label: invocation.label("to").map_or_else(
                || Label::contacts(&invocation.space),
                |chosen| chosen.join(&Label::contacts(&invocation.space)),
            ),
        };
        let mut read = self.store.read().await.map_err(failed)?;
        let mut newest = Vec::new();
        for (id, thread) in threads_of(invocation)? {
            let loaded = mail_core::read::thread(&mut read, thread)
                .await
                // A thread that cannot be read is one that is not there.
                .ok()
                .flatten();
            newest.push(
                loaded
                    .and_then(|loaded| loaded.messages.last().copied())
                    .ok_or(AppRefusal::NotFound(id))?,
            );
        }
        if newest.is_empty() {
            return Err(AppRefusal::Unsupported);
        }
        Ok((newest, to))
    }

    /// Forward the newest message of every conversation named to one contact, each as a message
    /// of its own from the account it arrived at, and queue them. All are queued or none is: one
    /// that cannot be takes back the ones before it.
    pub(super) async fn forward(&self, invocation: &Invocation) -> Result<Outcome, AppRefusal> {
        let (newest, to) = self.forwarding(invocation).await?;
        let mut queued: Vec<DraftId> = Vec::new();
        for message in newest {
            match self.forwarded(message, &to.value).await {
                Ok(draft) => queued.push(draft),
                Err(why) => {
                    for draft in queued {
                        if unsent(&self.store, draft, self.clock.now()).await.is_ok() {
                            self.drop_draft(draft).await;
                        }
                    }
                    return Err(AppRefusal::Failed(why));
                }
            }
        }
        let said = match queued.len() {
            1 => "Forward queued for delivery".to_owned(),
            n => format!("{n} forwards queued for delivery"),
        };
        Ok(outcome(Some(said), Some(Token::Unsend(queued)), None))
    }

    /// Forward `message` to `to` and queue it, as the draft that does: a draft that cannot be
    /// queued is discarded.
    async fn forwarded(&self, message: MessageId, to: &Address) -> Result<DraftId, String> {
        let draft = forward_kept(&self.store, message, to, self.clock.now())
            .await
            .map_err(|why| why.to_string())?;
        let sent = compose::send_with(
            &self.store,
            &self.secrets,
            &mail_logic::protection::no_passphrase,
            draft.id,
            self.clock.now(),
        )
        .await;
        match sent {
            Ok(_) => Ok(draft.id),
            Err(why) => {
                self.drop_draft(draft.id).await;
                Err(why.to_string())
            }
        }
    }

    /// What `forward` would send: to whom, and the forwards themselves. The forwarded words are
    /// the mail's, so they are labelled as mail; several forwards show as one, one after another.
    pub(super) async fn preview_forward(
        &self,
        invocation: &Invocation,
    ) -> Result<Preview, AppRefusal> {
        let (newest, to) = self.forwarding(invocation).await?;
        // Made in a transaction that is never committed: nothing is kept of what is previewed.
        let mut write = self.store.write().await.map_err(failed)?;
        let mut made: Vec<Draft> = Vec::new();
        for message in newest {
            made.push(
                compose::forward_unsaved_in(
                    &mut write,
                    message,
                    std::slice::from_ref(&to.value),
                    "",
                    self.clock.now(),
                    &TimeZone::system(),
                )
                .await
                .map_err(failed)?,
            );
        }
        drop(write);
        let theirs = |value: String| Labelled {
            value,
            label: Label::mail(&invocation.space),
        };
        Ok(Preview::Message {
            to: vec![Labelled {
                value: shown(&to.value),
                label: to.label,
            }],
            subject: theirs(
                made.iter()
                    .map(|draft| draft.subject.as_str())
                    .collect::<Vec<_>>()
                    .join(" · "),
            ),
            body: theirs(
                made.iter()
                    .map(|draft| draft.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n\n"),
            ),
        })
    }

    /// Discard a draft an action made. This process has no window, so no autosave of the draft is
    /// writing it back: nothing to wait for or to refuse.
    pub(super) async fn discard(&self, draft: DraftId) -> Result<(), UndoFault> {
        discarded(&self.store, draft)
            .await
            .map(drop)
            .map_err(|_| UndoFault::Gone)
    }

    /// Whether `draft` is queued or sent, and so can be taken back.
    async fn waiting(&self, draft: DraftId) -> bool {
        let Ok(mut read) = self.store.read().await else {
            return false;
        };
        mail_core::read::draft(&mut read, draft)
            .await
            .is_ok_and(|stored| stored.is_some_and(|stored| stored.state != SendState::Editing))
    }

    /// Take queued messages back to drafts. None left to take back (delivered, or taken back
    /// already) is `Gone`; some but not all is a `Conflict`.
    pub(super) async fn unsend(&self, drafts: &[DraftId]) -> Result<(), UndoFault> {
        let mut back = 0;
        for draft in drafts {
            if self.waiting(*draft).await
                && unsent(&self.store, *draft, self.clock.now()).await.is_ok()
            {
                back += 1;
            }
        }
        match back {
            0 => Err(UndoFault::Gone),
            n if n == drafts.len() => Ok(()),
            _ => Err(UndoFault::Conflict),
        }
    }
}

fn missing(param: &str) -> AppRefusal {
    AppRefusal::NeedsParam {
        param: param.to_owned(),
        options: Vec::new(),
    }
}
