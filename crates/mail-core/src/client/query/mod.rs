//! What can be asked: the store's facts, as values.
//!
//! Each is a fact about the mail and nothing more. Which of them a caller puts together, and what
//! it calls the result, is the caller's: a list of places is the accounts' folders and labels and
//! the saved views, and a number beside one is a [`Counts`] of the filter it lists.

mod unread;
mod unsent;
pub use unread::unread;
pub use unsent::{Held, HeldSend, Unsent, UnsentAnswer};

use crate::client::{Changed, ClientError, Query, Watch};
use crate::compose::Kept;
use jiff::Timestamp;
use mail_domain::{AccountId, DraftId, ReplyStands, ThreadId};
use mail_domain::{AccountPlan, Filter, Folder, Label, ServerLabels, View};
use mail_logic::rules::server::{Refusal, ServerCopy};
use mail_logic::scope::Scope;
use mail_store::{Read, StoreError};
use std::collections::BTreeMap;

/// Every account, oldest first, with its mailboxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Accounts;

/// One account and its mailboxes, as the store holds them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub id: AccountId,
    pub address: String,
    /// How the account reaches its server.
    pub plan: AccountPlan,
    /// Mail kept on this computer and never synced.
    pub local: bool,
    /// What the person calls the account, in place of its address.
    pub description: Option<String>,
    /// Whether the person paused its syncing.
    pub paused: bool,
    pub mailboxes: Mailboxes,
}

/// Whether an account has mailboxes of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mailboxes {
    /// POP3, or local mail: one mailbox, and nothing to name. Its labels are its own, and are
    /// all the organisation it has.
    One { labels: Vec<Label> },
    Many {
        /// The server's last listing. Empty until the first sync has asked.
        folders: Vec<Folder>,
        labels: Vec<Label>,
        /// Whether the server presents its labels as mailboxes, as Gmail does. Before the first
        /// connection nothing is known, and nothing is assumed.
        server_labels: ServerLabels,
    },
}

impl Account {
    /// The account's labels, whatever its mailboxes.
    pub fn labels(&self) -> &[Label] {
        match &self.mailboxes {
            Mailboxes::Many { labels, .. } | Mailboxes::One { labels } => labels,
        }
    }
}

impl Query for Accounts {
    type Output = Vec<Account>;

    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::ACCOUNTS | Watch::FOLDERS | Watch::LABELS)
    }

    /// An account whose folders or labels cannot be read has none, and the others still do.
    async fn run(&self, read: &mut Read, _now: Timestamp) -> Result<Vec<Account>, ClientError> {
        let stored = mail_store::account::list(read).await?;
        let mut accounts = Vec::with_capacity(stored.len());
        for account in stored {
            let caps = account.plan.incoming.caps();
            let labels = or_none(mail_store::label::list(read, &account.id).await, "labels");
            let mailboxes = if caps.lists_folders {
                let folders = mail_store::folder::list(read, &account.id).await;
                Mailboxes::Many {
                    folders: or_none(folders, "folders")
                        .into_iter()
                        .map(|stored| stored.folder)
                        .collect(),
                    labels,
                    server_labels: account
                        .caps
                        .map_or(ServerLabels::LocalOnly, |caps| caps.labels),
                }
            } else {
                Mailboxes::One { labels }
            };
            accounts.push(Account {
                description: account.description,
                paused: account.syncing == mail_store::account::Syncing::Paused,
                id: account.id,
                address: account.plan.address.clone(),
                local: !caps.has_server,
                plan: account.plan,
                mailboxes,
            });
        }
        Ok(accounts)
    }
}

fn or_none<T>(read: Result<Vec<T>, StoreError>, what: &str) -> Vec<T> {
    read.unwrap_or_else(|why| {
        log::warn!("an account's {what} could not be read: {why}");
        Vec::new()
    })
}

/// The saved views, in the order they were first kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Views;

impl Query for Views {
    type Output = Vec<View>;

    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::VIEWS)
    }

    async fn run(&self, read: &mut Read, _now: Timestamp) -> Result<Vec<View>, ClientError> {
        Ok(mail_store::view::list(read).await?)
    }
}

/// What is counted: the conversations a filter matches, of the accounts in a scope.
pub type Counting = (Scope, Filter);

/// How many conversations each filter matches in the accounts beside it, all counted in one
/// moment of the database.
///
/// Answered beside what was asked, so an answer is never read against another list by position.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Counts(pub Vec<Counting>);

/// Each thing counted, and how many there are. `None` where the count could not be made: no
/// number rather than a wrong one, and said in the log.
pub type Counted = Vec<(Counting, Option<u64>)>;

impl Counts {
    /// The count `counted` has for `counting`, if it counted it.
    pub fn of(counted: &Counted, counting: &Counting) -> Option<u64> {
        counted
            .iter()
            .find(|(asked, _)| asked == counting)
            .and_then(|(_, n)| *n)
    }
}

impl Query for Counts {
    type Output = Counted;

    /// The clock too: a snoozed conversation comes back when its time comes.
    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::THREADS | Watch::LABELS | Watch::CLOCK)
    }

    async fn run(&self, read: &mut Read, now: Timestamp) -> Result<Counted, ClientError> {
        let mut counted = Vec::with_capacity(self.0.len());
        for (scope, filter) in &self.0 {
            let n = count(read, scope, filter, now)
                .await
                .inspect_err(|why| log::warn!("a count failed: {why}"))
                // Said above; no number rather than a wrong one.
                .ok();
            counted.push(((scope.clone(), filter.clone()), n));
        }
        Ok(counted)
    }
}

/// How many conversations of the accounts in `scope` `filter` matches at `now`.
pub(super) async fn count(
    read: &mut Read,
    scope: &Scope,
    filter: &Filter,
    now: Timestamp,
) -> Result<u64, StoreError> {
    let everywhere = mail_store::thread::Scope {
        account: None,
        place: mail_store::thread::Place::Everywhere,
    };
    mail_store::filter::count(read, &scope.over(filter.clone()), &everywhere, now).await
}

/// What Favourites shows of a Space's pins: each pin's unread count, and the pinned conversations
/// themselves, most recently pinned first, all in one reading.
///
/// A pin is a filter the caller built (a person, a search); all of them are over the accounts of
/// `scope`, and `shown` is the most pinned conversations wanted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pins {
    pub scope: Scope,
    pub pins: Vec<Filter>,
    pub shown: u32,
}

/// What [`Pins`] read: the unread count of each pin, in the order asked, and the pinned
/// conversations. A count that could not be made is nothing, and said in the log.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Pinned {
    pub unread: Vec<u64>,
    pub threads: Vec<mail_domain::ThreadSummary>,
}

impl Query for Pins {
    type Output = Pinned;

    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::THREADS | Watch::LABELS | Watch::CLOCK)
    }

    async fn run(&self, read: &mut Read, now: Timestamp) -> Result<Pinned, ClientError> {
        use mail_domain::{PageReq, Property, Query as Asked, ReadState, Sort, SortDir};
        let mut unread = Vec::with_capacity(self.pins.len());
        for pin in &self.pins {
            let unread_of = Filter::And(vec![Filter::Read(ReadState::Unread), pin.clone()]);
            unread.push(
                count(read, &self.scope, &unread_of, now)
                    .await
                    .inspect_err(|why| log::warn!("a pin could not be counted: {why}"))
                    // Said above; a count that could not be made is nothing.
                    .unwrap_or(0),
            );
        }
        let threads = crate::read::threads(
            read,
            &Asked {
                filter: self.scope.over(Filter::Pinned),
                sort: Sort {
                    property: Property::Pin,
                    dir: SortDir::Desc,
                },
                page: PageReq {
                    after: None,
                    limit: self.shown,
                },
            },
            now,
        )
        .await?
        .items;
        Ok(Pinned { unread, threads })
    }
}

/// The drafts of the accounts in a scope, every kind: what Drafts lists, and from which
/// Scheduled and whatever shows a count of it are told. A draft written, sent, held or taken
/// back changes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftsOf(pub Scope);

impl Query for DraftsOf {
    fn bucket(&self) -> u64 {
        crate::client::live::bucket_of(&self.0)
    }

    type Output = Vec<mail_domain::Draft>;

    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::DRAFTS | Watch::OUTBOX | Watch::ACCOUNTS)
    }

    async fn run(&self, read: &mut Read, _now: Timestamp) -> Result<Self::Output, ClientError> {
        let mut drafts = Vec::new();
        for account in accounts_in(read, &self.0).await? {
            drafts.extend(crate::read::drafts(read, &account).await?);
        }
        Ok(drafts)
    }
}

/// The conversations of the accounts in a scope with a reply that has not left, and how it stands
/// ([`mail_store::draft::unsent_replies`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsentReplies(pub Scope);

impl Query for UnsentReplies {
    fn bucket(&self) -> u64 {
        crate::client::live::bucket_of(&self.0)
    }

    type Output = BTreeMap<ThreadId, ReplyStands>;

    /// Threads too: the message a draft answers may move to another conversation.
    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::DRAFTS | Watch::THREADS)
    }

    async fn run(&self, read: &mut Read, _now: Timestamp) -> Result<Self::Output, ClientError> {
        let mut replies = BTreeMap::new();
        for account in accounts_in(read, &self.0).await? {
            replies.extend(mail_store::draft::unsent_replies(read, &account).await?);
        }
        Ok(replies)
    }
}

/// A vacation reply that is on now in a scope, or one a server has not taken as it is kept:
/// `None` with neither.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replying {
    /// The first account whose server refused its reply, else the first with one on.
    pub account: AccountId,
    /// When the last of those on ends; `None` when one has no end, or none is on.
    pub until: Option<Timestamp>,
    /// That `account`'s server has refused the reply as kept here.
    pub unsent: Option<RefusedReply>,
}

/// A vacation reply a server refused to take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusedReply {
    /// Whether the reply is kept here, so on, or was switched off.
    pub kept: ReplyKept,
    pub why: Refusal,
}

/// How a reply stands here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyKept {
    On,
    Off,
}

/// The vacation replies on now in a scope, and those a server has not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VacationOn(pub Scope);

impl Query for VacationOn {
    fn bucket(&self) -> u64 {
        crate::client::live::bucket_of(&self.0)
    }

    type Output = Option<Replying>;

    /// The clock too: a reply starts and ends at its times.
    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::RULES | Watch::ACCOUNTS | Watch::CLOCK)
    }

    async fn run(&self, read: &mut Read, now: Timestamp) -> Result<Self::Output, ClientError> {
        let mut on: Option<(AccountId, Option<Timestamp>)> = None;
        let mut unsent: Option<(AccountId, RefusedReply)> = None;
        for account in accounts_in(read, &self.0).await? {
            let reply = mail_store::rule::vacation(read, &account).await?;
            if unsent.is_none()
                && let Some(stored) = mail_store::account::get(read, &account).await?
                && let Some(why) =
                    crate::rules::server::owed_to(read, &account, &stored.plan, ServerCopy::Reply)
                        .await?
                        .and_then(|owed| owed.refused)
            {
                let kept = match reply {
                    Some(_) => ReplyKept::On,
                    None => ReplyKept::Off,
                };
                unsent = Some((account.clone(), RefusedReply { kept, why }));
            }
            let Some(reply) = reply else {
                continue;
            };
            if reply.active_at(now) {
                let until = reply.during.to;
                on = Some(match on {
                    Some((first, had)) => (first, had.zip(until).map(|(one, two)| one.max(two))),
                    None => (account, until),
                });
            }
        }
        let until = on.as_ref().and_then(|(_, until)| *until);
        Ok(match unsent {
            Some((account, unsent)) => Some(Replying {
                account,
                until,
                unsent: Some(unsent),
            }),
            None => on.map(|(account, _)| Replying {
                account,
                until,
                unsent: None,
            }),
        })
    }
}

/// Where each draft of the accounts in a scope is kept, of those whose account keeps drafts on
/// its server ([`Kept`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftsKept(pub Scope);

impl Query for DraftsKept {
    fn bucket(&self) -> u64 {
        crate::client::live::bucket_of(&self.0)
    }

    type Output = BTreeMap<DraftId, Kept>;

    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::DRAFTS | Watch::DRAFT_COPIES | Watch::ACCOUNTS)
    }

    async fn run(&self, read: &mut Read, _now: Timestamp) -> Result<Self::Output, ClientError> {
        let mut kept = BTreeMap::new();
        for account in accounts_in(read, &self.0).await? {
            if !crate::compose::keeps_drafts(read, &account).await {
                continue;
            }
            for draft in crate::read::drafts(read, &account).await? {
                if let Some(at) = crate::compose::kept_at(read, &draft).await? {
                    kept.insert(draft.id, at);
                }
            }
        }
        Ok(kept)
    }
}

/// [`DraftsKept`] for one draft: `None` too when the draft is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DraftKept(pub DraftId);

impl Query for DraftKept {
    fn bucket(&self) -> u64 {
        crate::client::live::bucket_of(&self.0)
    }

    type Output = Option<Kept>;

    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::DRAFTS | Watch::DRAFT_COPIES | Watch::ACCOUNTS)
    }

    async fn run(&self, read: &mut Read, _now: Timestamp) -> Result<Self::Output, ClientError> {
        match crate::read::draft(read, self.0).await? {
            Some(draft) if crate::compose::keeps_drafts(read, &draft.account).await => {
                Ok(crate::compose::kept_at(read, &draft).await?)
            }
            Some(_) | None => Ok(None),
        }
    }
}

/// How many drafts of the accounts in a scope are only on their servers: copies that could not be
/// read as drafts here and are left there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftsOnServerOnly(pub Scope);

impl Query for DraftsOnServerOnly {
    fn bucket(&self) -> u64 {
        crate::client::live::bucket_of(&self.0)
    }

    type Output = u64;

    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::DRAFTS | Watch::ACCOUNTS)
    }

    async fn run(&self, read: &mut Read, _now: Timestamp) -> Result<Self::Output, ClientError> {
        let mut held = 0;
        for account in accounts_in(read, &self.0).await? {
            held += mail_store::draft::refused_count(read, &account).await?;
        }
        Ok(held)
    }
}

/// What was asked of the servers of the accounts in a scope and did not happen there, newest first:
/// kept until each is put away ([`crate::client::act::PutAway`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotDone(pub Scope);

impl Query for NotDone {
    fn bucket(&self) -> u64 {
        crate::client::live::bucket_of(&self.0)
    }

    type Output = Vec<mail_store::not_done::NotDone>;

    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::OUTBOX | Watch::ACCOUNTS)
    }

    async fn run(&self, read: &mut Read, _now: Timestamp) -> Result<Self::Output, ClientError> {
        let mut kept = mail_store::not_done::list(read).await?;
        kept.retain(|one| self.0.shows(one.account.clone()));
        Ok(kept)
    }
}

/// The accounts there are, of those in `scope`.
async fn accounts_in(read: &mut Read, scope: &Scope) -> Result<Vec<AccountId>, StoreError> {
    let accounts = mail_store::account::list(read).await?;
    Ok(scope.kept(accounts.iter().map(|account| &account.id)))
}

mod conversation;
mod conversations;
mod paces;
mod still_listed;
mod summaries;
pub use conversation::{Conversation, Messages};
pub use conversations::{Conversations, Found, How, Search, Which};
pub use paces::Paces;
pub use still_listed::StillListed;
pub use summaries::Summaries;

/// The people marked as VIPs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VipList;

impl Query for VipList {
    type Output = mail_logic::vip::Vips;

    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::CONTACTS | Watch::THREADS)
    }

    async fn run(
        &self,
        read: &mut Read,
        _now: Timestamp,
    ) -> Result<mail_logic::vip::Vips, ClientError> {
        Ok(crate::vip::read(read).await)
    }
}
