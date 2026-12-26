//! What a caller changes: [`Act`]s, applied in order in a task of the client's own.
//!
//! A change is the same rule the command line applies ([`crate::act`]): an op on a
//! conversation, taking one back, deleting one for good. The caller is handed a [`Ticket`] at
//! once and never waits on the store's writer; the ticket says what was done, and the
//! [`Generation`] a value has to be read at to show it.
//!
//! What a caller shows meanwhile is its own: [`after`] says what an op will make of a
//! conversation, as near as its summary tells, so a caller can stop listing it at once.

use crate::client::CallError;
use crate::error::CoreError;
use crate::runtime::Logged;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{
    Filter, LabelId, MatchCtx, MessageId, On, Op, OpPreview, ThreadSummary, View, ViewId,
};
use mail_logic::undo::Undo;
use mail_store::not_done::NotDoneId;
use mail_store::{Generation, Store, StoreError};
use std::future::Future;

/// A change the client makes, in a task of its own.
///
/// Each kind of change is a type, and what it came to is its [`Done`](Act::Done): the ticket
/// [`Client::act`](crate::client::Client::act) hands back is typed by it, so a caller reads what it asked
/// for without matching the answer to another kind of change.
pub trait Act: Send + 'static {
    /// What the change came to.
    type Done: Send + 'static;

    /// Make the change in `store`, at `now` by the client's clock. It opens the transactions it
    /// needs and commits each, so what it did is told to every listener as it is done.
    fn run(self, store: &Store, now: Timestamp) -> impl Future<Output = Self::Done> + Send;
}

/// Apply each op to what it is on, oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Perform {
    pub ops: Vec<(On, Op)>,
    /// Whether what an op moved to Trash is erased from there once the server holds it
    /// ([`crate::erase::mark_deleted`]), for a Delete that means "deletes now".
    pub then_erase: bool,
}

/// What was applied, each with what takes it back, and what was refused, each with why, in the
/// order they were asked for. What was refused changed nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[must_use]
pub struct Performed {
    pub done: Vec<(On, Op, Undo)>,
    pub refused: Vec<(On, CallError)>,
}

impl Act for Perform {
    type Done = Performed;

    async fn run(self, store: &Store, now: Timestamp) -> Performed {
        let Perform { ops, then_erase } = self;
        let (mut done, mut refused) = (Vec::new(), Vec::new());
        for (on, op) in ops {
            let undo = async {
                let mut write = store.write().await?;
                let undo = crate::act::perform_in(&mut write, on, op.clone(), now).await?;
                write.commit().await?;
                Ok::<_, CoreError>(undo)
            };
            match undo.await {
                Ok(undo) => done.push((on, op, undo)),
                Err(why) => refused.push((on, CallError::from(why))),
            }
        }
        if then_erase && done.iter().any(|(_, op, _)| *op == Op::Trash) {
            let undos: Vec<Undo> = done.iter().map(|(_, _, undo)| undo.clone()).collect();
            async {
                let mut write = store.write().await?;
                crate::erase::mark_deleted(&mut write, &undos, now).await?;
                write.commit().await
            }
            .await
            .or_log("what was trashed could not be marked");
        }
        Performed { done, refused }
    }
}

/// Take back each of these, newest first, as one change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakeBack(pub Vec<Undo>);

/// What was taken back, and what was refused, each with why, in the order they were asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct TookBack {
    pub back: Vec<Undo>,
    pub refused: Vec<(Undo, CallError)>,
}

impl Act for TakeBack {
    type Done = TookBack;

    /// In one commit, so what one action did is undone at once: nothing reads the store with half
    /// of it taken back.
    async fn run(self, store: &Store, _now: Timestamp) -> TookBack {
        let taken = async {
            let mut write = store.write().await?;
            let (mut back, mut refused) = (Vec::new(), Vec::new());
            for undo in &self.0 {
                match crate::act::take_back_in(&mut write, undo).await {
                    Ok(()) => back.push(undo.clone()),
                    Err(why @ CoreError::Act(_)) => {
                        refused.push((undo.clone(), CallError::from(why)));
                    }
                    Err(why) => return Err(why),
                }
            }
            write.commit().await?;
            Ok::<_, CoreError>(TookBack { back, refused })
        };
        // A write that failed took nothing back: all of it is still there to take.
        taken.await.unwrap_or_else(|why| {
            let why = CallError::from(why);
            TookBack {
                back: Vec::new(),
                refused: self
                    .0
                    .iter()
                    .map(|undo| (undo.clone(), why.clone()))
                    .collect(),
            }
        })
    }
}

/// Delete for good what each conversation holds in Trash or Spam, or each message that is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destroy(pub Vec<On>);

/// The messages deleted, and what was refused, each with why.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct Destroyed {
    pub gone: Vec<MessageId>,
    pub refused: Vec<(On, CallError)>,
}

impl Act for Destroy {
    type Done = Destroyed;

    async fn run(self, store: &Store, _now: Timestamp) -> Destroyed {
        let (mut gone, mut refused) = (Vec::new(), Vec::new());
        for on in self.0 {
            let destroyed = async {
                let mut write = store.write().await?;
                let gone = crate::act::destroy(&mut write, on).await?;
                write.commit().await?;
                Ok::<_, CoreError>(gone)
            };
            match destroyed.await {
                Ok(messages) => gone.extend(messages),
                Err(why) => refused.push((on, CallError::from(why))),
            }
        }
        Destroyed { gone, refused }
    }
}

/// Put away what was read of what did not happen on a server ([`crate::client::query::NotDone`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PutAway(pub Vec<NotDoneId>);

impl Act for PutAway {
    type Done = Result<(), CallError>;

    async fn run(self, store: &Store, _now: Timestamp) -> Result<(), CallError> {
        let put = async {
            let mut write = store.write().await?;
            for id in self.0 {
                mail_store::not_done::remove(&mut write, id).await?;
            }
            write.commit().await?;
            Ok::<_, CoreError>(())
        };
        put.await.map_err(CallError::from)
    }
}

/// What a person makes or forgets, written like an op is: off the thread that draws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Keep {
    /// A saved view, new or changed.
    View(View),
    /// A saved view, forgotten.
    ForgetView(ViewId),
    /// A label named for an account.
    Label { account: AccountId, name: String },
}

/// What a [`Keep`] came to: the label it made, for one that makes a label, else `None`; or why it
/// was not kept.
pub type Kept = Result<Option<LabelId>, String>;

impl Act for Keep {
    type Done = Kept;

    async fn run(self, store: &Store, _now: Timestamp) -> Kept {
        let kept = async {
            let mut write = store.write().await?;
            let made = match &self {
                Keep::View(view) => mail_store::view::put(&mut write, view).await.map(|()| None),
                Keep::ForgetView(id) => mail_store::view::remove(&mut write, *id)
                    .await
                    .map(|()| None),
                Keep::Label { account, name } => {
                    mail_store::label::create(&mut write, account, name)
                        .await
                        .map(Some)
                }
            }?;
            write.commit().await?;
            Ok::<_, StoreError>(made)
        };
        kept.await.map_err(|why| why.to_string())
    }
}

/// A change done: what it did, and the generation a value read at or after has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Acted<D> {
    pub done: D,
    pub generation: Generation,
}

/// What a change will have done, once it has. Awaited, or looked at without waiting.
#[derive(Debug)]
pub struct Ticket<D>(tokio::sync::oneshot::Receiver<Acted<D>>);

impl<D> Ticket<D> {
    pub(crate) fn new() -> (tokio::sync::oneshot::Sender<Acted<D>>, Ticket<D>) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        (tx, Ticket(rx))
    }

    /// What was done, if it has been; `None` while it waits.
    pub fn now(&mut self) -> Option<Acted<D>> {
        // `None` while it waits, and once the sender is gone
        self.0.try_recv().ok()
    }
}

impl<D> std::future::Future for Ticket<D> {
    /// `None` when the client stopped before the change was done.
    type Output = Option<Acted<D>>;

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        std::pin::Pin::new(&mut self.0).poll(cx).map(Result::ok)
    }
}

/// Make `change` in `store`, here.
pub(crate) async fn apply<A: Act>(store: &Store, change: A, now: Timestamp) -> Acted<A::Done> {
    let done = change.run(store, now).await;
    Acted {
        done,
        generation: *store.generation().borrow(),
    }
}

/// What `op` will make of the conversation `summary` sums up ([`Op::preview`]): where it is
/// filed, whether it is read, starred, labelled, snoozed, pinned. [`OpPreview::Unknown`] where the
/// summary does not say, and then a caller waits for the commit instead of guessing.
pub fn after(summary: &ThreadSummary, op: &Op) -> OpPreview {
    op.preview(summary)
}

/// Whether `op` takes the conversation `summary` sums up out of what `filter` lists at `now`:
/// it is listed now, and will not be. A filter the summary alone cannot answer (words in the
/// mail, a server folder, who the VIPs are) is never said to lose it, so a caller that hides on this hides
/// nothing it should have kept.
pub fn leaves(filter: &Filter, summary: &ThreadSummary, op: &Op, now: Timestamp) -> bool {
    let fits = |summary: &ThreadSummary| {
        filter.fit(&MatchCtx {
            summary,
            corpus: None,
            folders: &[],
            sizes: &[],
            cc: &[],
            vips: &[],
            attachments: &[],
            now,
        })
    };
    fits(summary)
        && match after(summary, op) {
            OpPreview::Gone => true,
            OpPreview::Becomes(next) => !fits(&next),
            OpPreview::Unknown => false,
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::testing::summary;
    use mail_domain::{LabelId, MailboxRole, ReadState, Snooze, Star};

    fn inbox() -> Filter {
        Filter::InMailbox(MailboxRole::Inbox)
    }

    #[test]
    fn what_an_op_takes_out_of_a_list() {
        let now = mail_domain::testing::now();
        let label = LabelId::generate();
        let unread = Filter::Read(ReadState::Unread);
        let starred = Filter::Starred(Star::Starred);
        let starred_row = ThreadSummary {
            star: Star::Starred,
            ..summary()
        };
        let snoozed_out = Filter::Not(Box::new(Filter::Snoozed));
        let words = Filter::Text(mail_domain::TextMatch::Contains("lunch".into()));
        let cases: Vec<(&str, Filter, ThreadSummary, Op, bool)> = vec![
            (
                "archived out of the inbox",
                inbox(),
                summary(),
                Op::Archive,
                true,
            ),
            (
                "trashed out of the inbox",
                inbox(),
                summary(),
                Op::Trash,
                true,
            ),
            (
                "filed out of the inbox",
                inbox(),
                summary(),
                Op::File(label),
                true,
            ),
            // Only what is in Trash or Spam is deleted, so a conversation in the inbox stays.
            (
                "deleting what is in the inbox",
                inbox(),
                summary(),
                Op::Destroy,
                false,
            ),
            (
                "deleted for good out of Trash",
                Filter::InMailbox(MailboxRole::Trash),
                ThreadSummary {
                    mailboxes: mail_domain::MailboxSet::only(MailboxRole::Trash),
                    ..summary()
                },
                Op::Destroy,
                true,
            ),
            (
                "starred, still in the inbox",
                inbox(),
                summary(),
                Op::SetStar(Star::Starred),
                false,
            ),
            (
                "read out of Unread",
                unread,
                summary(),
                Op::SetRead(ReadState::Read),
                true,
            ),
            (
                "unstarred out of Starred",
                starred.clone(),
                starred_row,
                Op::SetStar(Star::Unstarred),
                true,
            ),
            (
                "never listed, so not taken out",
                starred,
                summary(),
                Op::Archive,
                false,
            ),
            (
                "snoozed out of a list that leaves snoozed mail out",
                snoozed_out,
                summary(),
                Op::SetSnooze(Snooze::Until(now + jiff::SignedDuration::from_hours(24))),
                true,
            ),
            (
                "words the summary cannot answer",
                words,
                summary(),
                Op::Archive,
                false,
            ),
            (
                "the VIP list, which the summary does not carry",
                Filter::Vip,
                summary(),
                Op::Archive,
                false,
            ),
        ];
        for (what, filter, row, op, leaving) in cases {
            assert_eq!(leaves(&filter, &row, &op, now), leaving, "{what}");
        }
    }

    #[test]
    fn archiving_a_conversation_files_all_of_it_and_a_star_waits_for_the_commit() {
        let row = ThreadSummary {
            mailboxes: mail_domain::MailboxSet::only(MailboxRole::Inbox).with(MailboxRole::Sent),
            ..summary()
        };
        let OpPreview::Becomes(archived) = after(&row, &Op::Archive) else {
            panic!("an archive can be previewed");
        };
        // Every message moves, the copy in Sent too, as `Op::apply` moves them.
        assert_eq!(
            archived.mailboxes,
            mail_domain::MailboxSet::only(MailboxRole::Archive)
        );
        // A flag's colour is the newest starred message's, which a summary does not say.
        assert_eq!(after(&row, &Op::SetStar(Star::Starred)), OpPreview::Unknown);
    }
}
