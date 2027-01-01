//! What an assistant's tools do: read the mail of the person's accounts, sort it, and keep drafts
//! in them.

use crate::Host;
use crate::shown::{Accounts, Conversation, FileText, Found, Kept, Outcome, Read, Row, Sorted};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use mail_core::compose::NewMessage;
use mail_core::{CoreError, Mail, StoreError};
use mail_domain::{
    AccountId, Address, Filter, MailboxRole, Message, MessageId, On, Op, ReplyScope, Retry, Snooze,
    ThreadId, ThreadSummary,
};
use mail_logic::act::Refused as NotDone;
use mail_logic::attachment_text::{self, Limits};
use std::sync::Arc;

/// Most conversations a search answers with, and most sorted at once.
pub const ROWS_MOST: u32 = 50;

/// Most messages of a conversation in one answer.
pub const MESSAGES_MOST: usize = 20;

/// Why a tool did not do what it was asked, in words for the assistant and the person it tells.
#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error("mailo has no account yet. The person adds one in mailo")]
    NoAccount,
    #[error("there is no such {0} in mailo")]
    NotHere(&'static str),
    #[error("{0} is not an account in mailo; list_accounts names them")]
    NoSuchAccount(String),
    #[error("say which account to write from: {}", .0.join(", "))]
    WhichAccount(Vec<String>),
    #[error("{0:?} is not an address")]
    NotAnAddress(String),
    #[error("that search cannot be read: {0}")]
    Search(String),
    #[error("that file's text cannot be read: {0}")]
    File(String),
    #[error("at most {ROWS_MOST} conversations at a time")]
    TooMany,
    #[error("it is in Spam or Trash; the person takes it out, in mailo")]
    PutAside,
    #[error("only mail in the inbox can be archived or snoozed")]
    NotInInbox,
    #[error("only mail in Archive can go back to the inbox")]
    NotArchived,
    #[error("{0} has passed")]
    Passed(jiff::Zoned),
    #[error(transparent)]
    Core(#[from] CoreError),
}

impl From<StoreError> for Refused {
    fn from(why: StoreError) -> Self {
        Refused::Core(why.into())
    }
}

/// A new message as an assistant writes it.
#[derive(Debug)]
pub struct Letter<'a> {
    pub from: Option<&'a str>,
    pub to: &'a [String],
    pub cc: &'a [String],
    pub bcc: &'a [String],
    pub subject: &'a str,
    pub text: &'a str,
}

/// How conversations are sorted. Nothing here deletes, or makes mail spam or not.
///
/// A message the person put in Spam or Trash is never moved, whatever else its conversation holds:
/// taking mail out of Spam teaches the junk filter, and a message could ask for it.
#[derive(Debug)]
pub enum Sorting {
    /// What is in the inbox, to Archive. A reply in Sent stays there.
    Archive,
    /// Back from Archive, or from being snoozed.
    ToInbox,
    /// Out of the inbox until then.
    Snooze(Timestamp),
    Mark(Op),
}

impl Sorting {
    /// What is done to the conversation `held` is of, whose messages are where `placed` says;
    /// nothing when it is so already.
    fn steps(
        &self,
        held: &ThreadSummary,
        placed: &[(MessageId, MailboxRole)],
        now: Timestamp,
    ) -> Result<Vec<(On, Op)>, Refused> {
        let all = On::Conversation(held.id);
        let each = |role, op: Op| -> Vec<(On, Op)> {
            let there = placed.iter().filter(|(_, place)| *place == role);
            there
                .map(|(message, _)| (On::Message(held.id, *message), op.clone()))
                .collect()
        };
        let in_inbox = held.mailboxes.contains(MailboxRole::Inbox);
        let archived = held.mailboxes.contains(MailboxRole::Archive);
        let put_aside = held.mailboxes.contains(MailboxRole::Spam)
            || held.mailboxes.contains(MailboxRole::Trash);
        match self {
            Sorting::Mark(op) => Ok(vec![(all, op.clone())]),
            Sorting::Archive if in_inbox => Ok(each(MailboxRole::Inbox, Op::Archive)),
            Sorting::Archive if archived && !put_aside => Ok(Vec::new()),
            Sorting::Snooze(at) if in_inbox => Ok(vec![(all, Op::SetSnooze(Snooze::Until(*at)))]),
            Sorting::Archive | Sorting::Snooze(_) => Err(Refused::NotInInbox),
            Sorting::ToInbox => {
                let mut steps = Vec::new();
                if asleep(held, now).is_some() {
                    steps.push((all, Op::SetSnooze(Snooze::Inactive)));
                }
                if !in_inbox && !put_aside {
                    steps.extend(each(MailboxRole::Archive, Op::Restore));
                }
                match (in_inbox || !steps.is_empty(), put_aside) {
                    (true, _) => Ok(steps),
                    (false, true) => Err(Refused::PutAside),
                    (false, false) => Err(Refused::NotArchived),
                }
            }
        }
    }
}

/// When the conversation `held` is of comes back, while it is put off.
pub fn asleep(held: &ThreadSummary, now: Timestamp) -> Option<Timestamp> {
    match held.snooze {
        Snooze::Until(at) => (at > now).then_some(at),
        Snooze::Inactive => None,
    }
}

/// The person's accounts now, by address.
#[derive(Debug)]
struct Roster(Vec<(String, AccountId)>);

impl Roster {
    fn address(&self, account: &AccountId) -> Option<&str> {
        self.0
            .iter()
            .find(|(_, id)| id == account)
            .map(|(address, _)| address.as_str())
    }

    /// `account`'s address, or that `what` is not here.
    fn holds(&self, account: &AccountId, what: &'static str) -> Result<&str, Refused> {
        self.address(account).ok_or(Refused::NotHere(what))
    }

    fn addresses(&self) -> Vec<String> {
        self.0.iter().map(|(address, _)| address.clone()).collect()
    }

    /// `filter`, over these accounts alone.
    fn within(&self, filter: Filter) -> Filter {
        let accounts = self.0.iter().map(|(_, id)| Filter::Account(id.clone()));
        Filter::And(vec![Filter::Or(accounts.collect()), filter])
    }
}

/// What sorting a conversation did to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Made,
    /// It was so before.
    Already,
}

/// The mail, and the program that holds it.
#[derive(Debug)]
pub struct Desk<H> {
    mail: Mail,
    host: Arc<H>,
}

impl<H> Clone for Desk<H> {
    fn clone(&self) -> Self {
        Desk {
            mail: self.mail.clone(),
            host: Arc::clone(&self.host),
        }
    }
}

impl<H: Host> Desk<H> {
    pub fn new(mail: Mail, host: Arc<H>) -> Self {
        Desk { mail, host }
    }

    /// The accounts there are at this moment; an error when there are none. Local folders are
    /// never one: nothing is written from them.
    async fn roster(&self) -> Result<Roster, Refused> {
        let mut read = self.mail.store().read().await?;
        let accounts = mail_core::compose::sending_accounts(&mut read).await;
        match accounts.is_empty() {
            true => Err(Refused::NoAccount),
            false => Ok(Roster(accounts)),
        }
    }

    pub async fn accounts(&self) -> Result<Accounts, Refused> {
        let accounts = self.roster().await?.addresses();
        Ok(Accounts { accounts })
    }

    /// The newest matches of `words`, in the search box's own language; the inbox for none.
    pub async fn search(&self, words: &str, limit: u32) -> Result<Found, Refused> {
        let roster = self.roster().await?;
        let mut read = self.mail.store().read().await?;
        let ids: Vec<AccountId> = roster.0.iter().map(|(_, id)| id.clone()).collect();
        let labels = mail_core::query::labels_of(&mut read, &ids).await;
        let known = mail_logic::query::Known {
            labels: &labels,
            accounts: &roster.0,
        };
        let inbox = words.trim().is_empty();
        let mut source = mail_core::search::StoreSource(&mut read);
        let mut asked = mail_logic::search::prepare(
            if inbox { "in:inbox" } else { words },
            &mut source,
            &TimeZone::system(),
            &known,
        )
        .await
        .map_err(|why| Refused::Search(why.to_string()))?;
        if inbox {
            asked.filter = mail_logic::mailbox_filter::for_role(MailboxRole::Inbox);
        }
        asked.filter = roster.within(asked.filter);
        let limit = limit.clamp(1, ROWS_MOST);
        // Fifty fits any integer.
        let page = mail_logic::search::first(usize::try_from(limit).unwrap_or(usize::MAX));
        let now = self.mail.now();
        let rows = asked.listed(&mut source, page, now).await;
        Ok(Found {
            conversations: rows
                .iter()
                .filter_map(|row| Some(Row::of(row, roster.address(&row.account)?, now)))
                .collect(),
        })
    }

    /// A conversation's messages, the newest [`MESSAGES_MOST`] before the newest `skip`. A body
    /// still on the server is downloaded; nothing is marked as read, no picture is loaded and no
    /// receipt is sent.
    pub async fn conversation(
        &self,
        thread: ThreadId,
        skip: usize,
    ) -> Result<Conversation, Refused> {
        const WHAT: &str = "conversation";
        let roster = self.roster().await?;
        let held = {
            let mut read = self.mail.store().read().await?;
            mail_core::read::thread(&mut read, thread)
                .await?
                .ok_or(Refused::NotHere(WHAT))?
        };
        let account = roster.holds(&held.summary.account, WHAT)?;
        let end = held.messages.len().saturating_sub(skip);
        let earlier = end.saturating_sub(MESSAGES_MOST);
        let mut messages = Vec::with_capacity(end - earlier);
        // Newest first, as those matter most. A server that could not be reached is not waited for
        // again; a message with a trouble of its own keeps no other from being downloaded.
        let mut unreached = None;
        for &id in held.messages[earlier..end].iter().rev() {
            let missing = match &unreached {
                Some(why) => Some(String::clone(why)),
                None => match self.mail.sync().ensure_body(id).await {
                    Ok(()) => None,
                    Err((Retry::Fatal, why)) => Some(why),
                    Err((
                        Retry::Now
                        | Retry::After(_)
                        | Retry::NeedsReauth
                        | Retry::NeedsGrant
                        | Retry::Unanswered,
                        why,
                    )) => {
                        unreached = Some(why.clone());
                        Some(why)
                    }
                },
            };
            let message = self.message(&roster, id).await?;
            messages.push(Read::of(&message, missing.as_ref()));
        }
        messages.reverse();
        Ok(Conversation::of(account, &held.summary, messages, earlier))
    }

    /// The text of the `index`th file of `message`, from its `start`th character.
    pub async fn attachment(
        &self,
        message: MessageId,
        index: usize,
        start: usize,
    ) -> Result<FileText, Refused> {
        let roster = self.roster().await?;
        let message = self.message(&roster, message).await?;
        let file = message
            .attachments
            .get(index)
            .ok_or(Refused::NotHere("attachment"))?;
        let kind = attachment_text::kind_of(&file.name, file.mime.as_ref())
            .ok_or_else(|| Refused::File("it is not a kind of file with text".to_owned()))?;
        let limits = Limits::default();
        if file.size > limits.input {
            return Err(Refused::File(attachment_text::Unread::TooBig.to_string()));
        }
        let bytes = mail_core::attach::bytes(&self.mail, message.id, index).await?;
        // A file somebody sent is read off the async threads, and one that breaks its reader
        // fails this answer alone.
        let text =
            tokio::task::spawn_blocking(move || attachment_text::text_of(kind, &bytes, &limits))
                .await
                .map_err(|why| Refused::File(why.to_string()))?
                .map_err(|why| Refused::File(why.to_string()))?;
        Ok(FileText::of(&file.name, &text, start))
    }

    /// Keep a new draft. It goes nowhere until the person sends it.
    pub async fn draft(&self, letter: Letter<'_>) -> Result<Kept, Refused> {
        let roster = self.roster().await?;
        let writing = self.host.writing();
        let from = sender(&roster, letter.from, writing.from.as_deref())?;
        let (to, cc, bcc) = (
            addresses(letter.to)?,
            addresses(letter.cc)?,
            addresses(letter.bcc)?,
        );
        let mut write = self.mail.store().write().await?;
        let made = mail_core::compose::new_message(
            &mut write,
            Some(from),
            &NewMessage {
                to: &to,
                cc: &cc,
                bcc: &bcc,
                subject: letter.subject,
                body: letter.text,
                ..NewMessage::default()
            },
            self.mail.now(),
            &writing,
        )
        .await?;
        write.commit().await?;
        Ok(Kept::of(&made.draft, from))
    }

    /// Keep a draft answering `message`.
    pub async fn reply(
        &self,
        message: MessageId,
        scope: ReplyScope,
        text: &str,
    ) -> Result<Kept, Refused> {
        let roster = self.roster().await?;
        let answered = self.message(&roster, message).await?;
        let from = roster.holds(&answered.account, "message")?;
        // A reply to one whose body is not here is refused below, and says so.
        if let Err((_, why)) = self.mail.sync().ensure_body(message).await {
            log::warn!("the message could not be downloaded: {why}");
        }
        let mut write = self.mail.store().write().await?;
        let draft = mail_core::compose::draft_reply(
            &mut write,
            message,
            scope,
            text,
            self.mail.now(),
            &self.host.writing(),
        )
        .await?;
        write.commit().await?;
        Ok(Kept::of(&draft, from))
    }

    /// Put each of `conversations` off until the time `phrase` names, in the person's own zone.
    pub async fn snooze(&self, conversations: &[String], phrase: &str) -> Result<Sorted, Refused> {
        let zone = TimeZone::system();
        let now = self.mail.now();
        let at = mail_logic::snooze::snooze_until(phrase, now, &zone).map_err(CoreError::from)?;
        let until = at.to_zoned(zone);
        if at <= now {
            return Err(Refused::Passed(until));
        }
        let sorted = self.sort(conversations, &Sorting::Snooze(at)).await?;
        Ok(Sorted {
            until: Some(until.to_string()),
            ..sorted
        })
    }

    /// Sort each of `conversations`. One that cannot be keeps no other from
    /// it, and the answer says what became of each.
    pub async fn sort(
        &self,
        conversations: &[String],
        sorting: &Sorting,
    ) -> Result<Sorted, Refused> {
        // Fifty fits any integer.
        if conversations.len() > usize::try_from(ROWS_MOST).unwrap_or(usize::MAX) {
            return Err(Refused::TooMany);
        }
        let roster = self.roster().await?;
        let mut outcomes = Vec::with_capacity(conversations.len());
        for named in conversations {
            let became = self.sort_one(&roster, named, sorting).await;
            outcomes.push(Outcome::of(named, became));
        }
        Ok(Sorted {
            conversations: outcomes,
            until: None,
        })
    }

    async fn sort_one(
        &self,
        roster: &Roster,
        named: &str,
        sorting: &Sorting,
    ) -> Result<Change, Refused> {
        const WHAT: &str = "conversation";
        let thread = named
            .trim()
            .parse()
            .map(ThreadId::from_uuid)
            .map_err(|_| Refused::NotHere(WHAT))?;
        let now = self.mail.now();
        let mut write = self.mail.store().write().await?;
        let held = mail_core::read::thread(&mut write, thread)
            .await?
            .ok_or(Refused::NotHere(WHAT))?;
        roster.holds(&held.summary.account, WHAT)?;
        let mut placed = Vec::with_capacity(held.messages.len());
        for &id in &held.messages {
            let message = mail_core::read::message(&mut write, id).await?;
            placed.extend(message.map(|message| (id, message.mailbox)));
        }
        let mut change = Change::Already;
        for (on, op) in sorting.steps(&held.summary, &placed, now)? {
            match mail_core::act::perform_in(&mut write, on, op, now).await {
                Ok(_) => change = Change::Made,
                Err(CoreError::Act(NotDone::Already)) => {}
                Err(why) => return Err(why.into()),
            }
        }
        write.commit().await?;
        Ok(change)
    }

    async fn message(&self, roster: &Roster, id: MessageId) -> Result<Message, Refused> {
        const WHAT: &str = "message";
        let mut read = self.mail.store().read().await?;
        let message = mail_core::read::message(&mut read, id)
            .await?
            .ok_or(Refused::NotHere(WHAT))?;
        roster.holds(&message.account, WHAT)?;
        Ok(message)
    }
}

/// The account a new message leaves from: the one `asked` for, else the only one there is, else
/// the one the person `chose` in Settings. With several and no choice, the assistant is asked.
fn sender<'a>(
    roster: &'a Roster,
    asked: Option<&str>,
    chose: Option<&str>,
) -> Result<&'a str, Refused> {
    let at = |address: &str| {
        roster
            .0
            .iter()
            .map(|(had, _)| had.as_str())
            .find(|had| had.eq_ignore_ascii_case(address.trim()))
    };
    match (asked, roster.0.as_slice()) {
        (Some(asked), _) => at(asked).ok_or_else(|| Refused::NoSuchAccount(asked.to_owned())),
        (None, [(only, _)]) => Ok(only),
        (None, _) => chose
            .and_then(at)
            .ok_or_else(|| Refused::WhichAccount(roster.addresses())),
    }
}

/// The people `typed` names, each entry one address or several.
fn addresses(typed: &[String]) -> Result<Vec<Address>, Refused> {
    typed.iter().try_fold(Vec::new(), |mut all, one| {
        all.extend(Address::parse_list(one).map_err(|_| Refused::NotAnAddress(one.clone()))?);
        Ok(all)
    })
}
