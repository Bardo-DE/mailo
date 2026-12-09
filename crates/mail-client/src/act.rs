//! What a caller changes: [`Act`]s, applied in order on a thread of the client's own.
//!
//! A change is the same rule the command line applies ([`mail_core::act`]): an op on a
//! conversation, taking one back, deleting one for good. The caller is handed a [`Ticket`] at
//! once and never waits on the store's writer; the ticket says what was done, and the
//! [`Generation`] a value has to be read at to show it.
//!
//! What a caller shows meanwhile is its own: [`after`] says what an op will make of a
//! conversation, as near as its summary tells, so a caller can stop listing it at once.

use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{
    Filter, LabelId, MatchCtx, MessageId, Op, OpPreview, Target, ThreadId, ThreadSummary, View,
    ViewId,
};
use mail_logic::undo::Undo;
use mail_store::{Generation, SqliteStore, Store};

/// A change the client makes, on a thread of its own.
///
/// Each kind of change is a type, and what it came to is its [`Done`](Act::Done): the ticket
/// [`Client::act`](crate::Client::act) hands back is typed by it, so a caller reads what it asked
/// for without matching the answer to another kind of change.
pub trait Act: Send + 'static {
    /// What the change came to.
    type Done: Send + 'static;

    /// Make the change in `store`, at `now` by the client's clock.
    fn run(self, store: &SqliteStore, now: Timestamp) -> Self::Done;
}

/// Apply each op to its conversation, oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Perform {
    pub ops: Vec<(ThreadId, Op)>,
    /// Conversations whose op reaches only the one message named, not the conversation whole:
    /// a message opened alone from a list that shows a message to a row.
    pub alone: Vec<(ThreadId, MessageId)>,
    /// Whether what an op moved to Trash is erased from there once the server holds it
    /// ([`mail_core::erase::mark_deleted`]), for a Delete that means "deletes now".
    pub then_erase: bool,
}

/// The ops that were applied, each with what takes it back. One that was refused is not here.
pub type Performed = Vec<(ThreadId, Op, Undo)>;

impl Act for Perform {
    type Done = Performed;

    fn run(self, store: &SqliteStore, now: Timestamp) -> Performed {
        let Perform {
            ops,
            alone,
            then_erase,
        } = self;
        let accounts = mail_core::gather::acting_accounts(store);
        let done: Performed = ops
            .into_iter()
            .filter_map(|(thread, op)| {
                let target = match alone.iter().find(|(of, _)| *of == thread) {
                    Some((_, message)) => Target::Messages(vec![*message]),
                    None => Target::Threads(vec![thread]),
                };
                mail_core::act::perform_with(store, &accounts, thread, target, op.clone())
                    .map(|undo| (thread, op, undo))
            })
            .collect();
        if then_erase && done.iter().any(|(_, op, _)| *op == Op::Trash) {
            let undos: Vec<Undo> = done.iter().map(|(_, _, undo)| undo.clone()).collect();
            mail_core::erase::mark_deleted(store, &undos, now);
        }
        done
    }
}

/// Take back each of these, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakeBack(pub Vec<Undo>);

/// What was taken back, and what was refused, in the order they were asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TookBack {
    pub back: Vec<Undo>,
    pub refused: Vec<Undo>,
}

impl Act for TakeBack {
    type Done = TookBack;

    fn run(self, store: &SqliteStore, _now: Timestamp) -> TookBack {
        let accounts = mail_core::gather::acting_accounts(store);
        let (back, refused) = self
            .0
            .into_iter()
            .partition(|undo| mail_core::act::take_back_with(store, &accounts, undo));
        TookBack { back, refused }
    }
}

/// Delete for good what each conversation holds in Trash or Spam.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destroy(pub Vec<ThreadId>);

impl Act for Destroy {
    /// The messages deleted.
    type Done = Vec<MessageId>;

    fn run(self, store: &SqliteStore, _now: Timestamp) -> Vec<MessageId> {
        self.0
            .into_iter()
            .filter_map(|thread| mail_core::act::destroy(store, thread))
            .flatten()
            .collect()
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

    fn run(self, store: &SqliteStore, _now: Timestamp) -> Kept {
        match self {
            Keep::View(view) => store.put_view(&view).map(|()| None),
            Keep::ForgetView(id) => store.delete_view(id).map(|()| None),
            Keep::Label { account, name } => store.create_label(account, &name).map(Some),
        }
        .map_err(|why| why.to_string())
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
pub(crate) fn apply<A: Act>(store: &SqliteStore, change: A, now: Timestamp) -> Acted<A::Done> {
    let done = change.run(store, now);
    Acted {
        done,
        generation: store.generation(),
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
