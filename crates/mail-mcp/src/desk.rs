//! The one door to the mail an assistant may use: every read and every draft goes through
//! [`Desk::open`], which says which accounts those are.

use crate::Host;
use crate::shown::{Accounts, Conversation, FileText, Found, Kept, Read, Row};
use jiff::tz::TimeZone;
use mail_core::compose::NewMessage;
use mail_core::{CoreError, Mail, StoreError};
use mail_domain::{
    AccountId, Address, DraftId, Filter, MailboxRole, Message, MessageId, ReplyScope, Retry,
    ThreadId,
};
use mail_logic::attachment_text::{self, Limits};
use std::sync::Arc;

/// Most conversations a search answers with.
pub const ROWS_MOST: u32 = 50;

/// Most messages of a conversation in one answer.
pub const MESSAGES_MOST: usize = 20;

/// Why a tool did not do what it was asked, in words for the assistant and the person it tells.
#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error(
        "no account is open to assistants. The person allows one in mailo's Settings, on the account's page"
    )]
    NoAccount,
    /// Never says whether what was named exists: that is another account's business.
    #[error("there is no such {0} in the accounts open to assistants")]
    NotHere(&'static str),
    #[error("{0} is not an account open to assistants; list_accounts names them")]
    NotAllowed(String),
    #[error("say which account to write from: {}", .0.join(", "))]
    WhichAccount(Vec<String>),
    #[error("{0:?} is not an address")]
    NotAnAddress(String),
    #[error("that search cannot be read: {0}")]
    Search(String),
    #[error("that file's text cannot be read: {0}")]
    File(String),
    #[error("the draft is kept in mailo, but its window did not open: {0}")]
    Window(String),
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

/// The accounts allowed now, by address.
#[derive(Debug)]
struct Open(Vec<(String, AccountId)>);

impl Open {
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

/// The mail, and the person's say over it.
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

    /// The accounts allowed at this moment; an error when there are none. Local folders are never
    /// one: nothing is written from them, and no switch opens them.
    async fn open(&self) -> Result<Open, Refused> {
        let accounts = {
            let mut read = self.mail.store().read().await?;
            mail_core::compose::sending_accounts(&mut read).await
        };
        let every = accounts.iter().map(|(address, _)| address.clone());
        let allowed = self.host.allowed(every.collect());
        let open: Vec<_> = accounts
            .into_iter()
            .filter(|(address, _)| allowed.contains(address))
            .collect();
        match open.is_empty() {
            true => Err(Refused::NoAccount),
            false => Ok(Open(open)),
        }
    }

    pub async fn accounts(&self) -> Result<Accounts, Refused> {
        let accounts = self.open().await?.addresses();
        Ok(Accounts { accounts })
    }

    /// The newest matches of `words`, in the search box's own language; the inbox for none.
    pub async fn search(&self, words: &str, limit: u32) -> Result<Found, Refused> {
        let open = self.open().await?;
        let mut read = self.mail.store().read().await?;
        let ids: Vec<AccountId> = open.0.iter().map(|(_, id)| id.clone()).collect();
        let labels = mail_core::query::labels_of(&mut read, &ids).await;
        let known = mail_logic::query::Known {
            labels: &labels,
            accounts: &open.0,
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
        asked.filter = open.within(asked.filter);
        let limit = limit.clamp(1, ROWS_MOST);
        // Fifty fits any integer.
        let page = mail_logic::search::first(usize::try_from(limit).unwrap_or(usize::MAX));
        let rows = asked.listed(&mut source, page, self.mail.now()).await;
        Ok(Found {
            conversations: rows
                .iter()
                .filter_map(|row| Some(Row::of(row, open.address(&row.account)?)))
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
        let open = self.open().await?;
        let held = {
            let mut read = self.mail.store().read().await?;
            mail_core::read::thread(&mut read, thread)
                .await?
                .ok_or(Refused::NotHere(WHAT))?
        };
        let account = open.holds(&held.summary.account, WHAT)?;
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
            let message = self.message(&open, id).await?;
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
        let open = self.open().await?;
        let message = self.message(&open, message).await?;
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
        let open = self.open().await?;
        let writing = self.host.writing();
        let from = sender(&open, letter.from, writing.from.as_deref())?;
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
        let open = self.open().await?;
        let answered = self.message(&open, message).await?;
        let from = open.holds(&answered.account, "message")?;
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

    /// Show a draft to the person, in mailo.
    pub async fn show(&self, draft: DraftId) -> Result<(), Refused> {
        const WHAT: &str = "draft";
        let open = self.open().await?;
        let account = {
            let mut read = self.mail.store().read().await?;
            mail_core::read::draft(&mut read, draft)
                .await?
                .ok_or(Refused::NotHere(WHAT))?
                .account
        };
        open.holds(&account, WHAT)?;
        self.host.open(draft).await.map_err(Refused::Window)
    }

    async fn message(&self, open: &Open, id: MessageId) -> Result<Message, Refused> {
        const WHAT: &str = "message";
        let mut read = self.mail.store().read().await?;
        let message = mail_core::message::worded(&mut read, id)
            .await?
            .ok_or(Refused::NotHere(WHAT))?;
        open.holds(&message.account, WHAT)?;
        Ok(message)
    }
}

/// The account a new message leaves from: the one `asked` for, else the only one there is, else
/// the one the person `chose` in Settings. With several and no choice, the assistant is asked.
fn sender<'a>(
    open: &'a Open,
    asked: Option<&str>,
    chose: Option<&str>,
) -> Result<&'a str, Refused> {
    let at = |address: &str| {
        open.0
            .iter()
            .map(|(had, _)| had.as_str())
            .find(|had| had.eq_ignore_ascii_case(address.trim()))
    };
    match (asked, open.0.as_slice()) {
        (Some(asked), _) => at(asked).ok_or_else(|| Refused::NotAllowed(asked.to_owned())),
        (None, [(only, _)]) => Ok(only),
        (None, _) => chose
            .and_then(at)
            .ok_or_else(|| Refused::WhichAccount(open.addresses())),
    }
}

/// The people `typed` names, each entry one address or several.
fn addresses(typed: &[String]) -> Result<Vec<Address>, Refused> {
    typed.iter().try_fold(Vec::new(), |mut all, one| {
        all.extend(Address::parse_list(one).map_err(|_| Refused::NotAnAddress(one.clone()))?);
        Ok(all)
    })
}
