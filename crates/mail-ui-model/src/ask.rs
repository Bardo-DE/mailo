//! What the window is asked to open: one conversation, one account's inbox or drafts, a reply, an
//! archive, a `mailto:` link, or the window itself.
//!
//! Each ask is one type that says how it is written as a URI and as a command line, which
//! Space it arrives in, what it shows and what it does there ([`Ask`]). The same seven answer
//! everywhere an ask comes from: the command line (`mailo open <thread>`, [`parse_args`]), a
//! second process or a notification server over the bus (a URI, [`parse_uri`]),
//! and the window's own launch. A click's activation token goes with the ask once, in
//! an [`Open`].
//!
//! `mailo open --reply <thread>` and `--archive <thread>` are a banner's buttons;
//! `mailo open --inbox <account>` is a summary's click, and `--drafts <account>` that of a
//! message not sent. `mailo mailto:…` is how the desktop
//! runs the scheme's handler (`packaging/io.github.PoHsuanLai.mailo.desktop`, `%u`). Everything else on the
//! command line is the CLI's, and [`parse_args`] says so by answering `None`.
//!
//! What the window does with an ask (show it, run it) is the window's: it reads [`Ask::kind`].
//! Here is only what an ask is and how it is written, which the command line needs as well.

use crate::copy::errors;
use email_headers::MailtoUri;
use mail_core::client::Client;
use mail_domain::AccountId;
use mail_domain::{DraftId, ThreadId};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// A future an ask answers with, boxed so that [`Ask`] stays one trait object.
pub type Answer<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Something a person or another program asks the window to open.
pub trait Ask: Send + Sync + std::fmt::Debug {
    /// The ask as the URI a running window is handed: `mailo:thread/<id>`, `mailto:…`.
    fn uri(&self) -> String;

    /// The ask as the command line that starts a window on it: `["open", "--reply", "<id>"]`.
    fn args(&self) -> Vec<String>;

    /// The account whose mail this shows, to arrive in a Space that holds it. `None` names no
    /// account, and keeps the window in the Space it is in.
    fn account<'a>(&'a self, _client: &'a Client) -> Answer<'a, Option<AccountId>> {
        Box::pin(std::future::ready(None))
    }

    /// What the ask is, for whoever acts on it.
    fn kind(&self) -> Kind<'_>;
}

/// The seven asks, as a window tells them apart.
#[derive(Debug, Clone, Copy)]
pub enum Kind<'a> {
    Thread(ThreadId),
    Reply(ThreadId),
    Archive(ThreadId),
    Inbox(&'a AccountId),
    Drafts(&'a AccountId),
    Mailto(&'a Mailto),
    Raise,
}

/// An ask and the activation token that came with it: what a launcher, a notification click or a
/// second launch handed over, which a compositor wants to see before it lets a window that exists
/// take the keyboard.
#[derive(Debug, Clone)]
pub struct Open {
    pub ask: Arc<dyn Ask>,
    pub token: Option<ActivationToken>,
}

impl Open {
    /// `ask`, with the click's `token` if it had one.
    pub fn new(ask: impl Ask + 'static, token: Option<ActivationToken>) -> Open {
        Open {
            ask: Arc::new(ask),
            token,
        }
    }

    /// The plain start: raise the window and show what it shows.
    pub fn raise() -> Open {
        Open::new(Raise, None)
    }
}

impl PartialEq for Open {
    fn eq(&self, other: &Open) -> bool {
        self.token == other.token && self.ask.uri() == other.ask.uri()
    }
}

impl Eq for Open {}

/// `ask` as a shared one.
fn shared(ask: impl Ask + 'static) -> Arc<dyn Ask> {
    Arc::new(ask)
}

/// The ask `uri` makes, or `None` for one that is not of ours.
pub fn parse_uri(uri: &str) -> Option<Arc<dyn Ask>> {
    Thread::from_uri(uri)
        .map(shared)
        .or_else(|| Reply::from_uri(uri).map(shared))
        .or_else(|| Archive::from_uri(uri).map(shared))
        .or_else(|| Inbox::from_uri(uri).map(shared))
        .or_else(|| Drafts::from_uri(uri).map(shared))
        .or_else(|| Mailto::parse(uri).map(shared))
        .or_else(|| Raise::from_uri(uri).map(shared))
}

/// The window's reading of the command line: `None` when the arguments are a CLI command, else
/// the ask, or why `open` could not be read.
///
/// A `mailto:` link is read only as a lone argument: a desktop runs the handler with exactly the
/// link (`Exec=mailo %u`), and a link beside other words is a command line nobody's desktop wrote.
pub fn parse_args(args: &[String]) -> Option<Result<Arc<dyn Ask>, String>> {
    if let [text] = args
        && let Some(link) = Mailto::parse(text)
    {
        return Some(Ok(shared(link)));
    }
    match args {
        [] => Some(Ok(shared(Raise))),
        [open, rest @ ..] if open == "open" => Some(match rest {
            [inbox, account] if inbox == "--inbox" => AccountId::parse(account)
                .map(|account| shared(Inbox(account)))
                .map_err(|_| errors::not_an_account_id(account)),
            [inbox] if inbox == "--inbox" => Err(errors::OPEN_INBOX_NEEDS_ACCOUNT.to_owned()),
            [drafts, account] if drafts == "--drafts" => AccountId::parse(account)
                .map(|account| shared(Drafts(account)))
                .map_err(|_| errors::not_an_account_id(account)),
            [drafts] if drafts == "--drafts" => Err(errors::OPEN_DRAFTS_NEEDS_ACCOUNT.to_owned()),
            [reply, thread] if reply == "--reply" => {
                thread_arg(thread).map(|thread| shared(Reply(thread)))
            }
            [archive, thread] if archive == "--archive" => {
                thread_arg(thread).map(|thread| shared(Archive(thread)))
            }
            [link] if let Some(link) = Mailto::parse(link) => Ok(shared(link)),
            [thread] => thread_arg(thread).map(|thread| shared(Thread(thread))),
            [] => Err(errors::OPEN_NEEDS_THREAD.to_owned()),
            _ => Err(errors::OPEN_TAKES_ONE_THREAD.to_owned()),
        }),
        _ => None,
    }
}

/// The conversation a command-line word names.
fn thread_arg(text: &str) -> Result<ThreadId, String> {
    text.parse()
        .map(ThreadId::from_uuid)
        .map_err(|_| errors::not_a_thread_id(text))
}

/// The conversation `uri` names after `prefix`, or `None`.
fn thread_after(uri: &str, prefix: &str) -> Option<ThreadId> {
    uri.strip_prefix(prefix)?
        .parse()
        .ok()
        .map(ThreadId::from_uuid)
}

/// The account `thread` is in, as the client has it: `None` for a conversation it does not have
/// (deleted since the banner, or never this Profile's). It is still opened, where the window is,
/// and the reader says what it can.
async fn account_of_thread(client: &Client, thread: ThreadId) -> Option<AccountId> {
    client
        .stored()
        .thread(thread)
        .await
        // A conversation the client cannot read has no account to arrive in; the reader says why.
        .ok()
        .map(|thread| thread.summary.account)
}

/// A conversation, opened in the reader over the Inbox.
#[derive(Debug, Clone, Copy)]
pub struct Thread(pub ThreadId);

impl Thread {
    /// The scheme and path of a conversation's URI: `mailo:thread/<id>`.
    pub const PREFIX: &'static str = "mailo:thread/";

    /// The conversation `uri` names, or `None` for one that is not a conversation of ours.
    pub fn from_uri(uri: &str) -> Option<Thread> {
        thread_after(uri, Self::PREFIX).map(Thread)
    }
}

impl Ask for Thread {
    fn uri(&self) -> String {
        format!("{}{}", Self::PREFIX, self.0)
    }

    fn args(&self) -> Vec<String> {
        vec!["open".to_owned(), self.0.to_string()]
    }

    fn account<'a>(&'a self, client: &'a Client) -> Answer<'a, Option<AccountId>> {
        Box::pin(account_of_thread(client, self.0))
    }

    fn kind(&self) -> Kind<'_> {
        Kind::Thread(self.0)
    }
}

/// A reply to a conversation, opened in the composer: a banner's Reply button.
#[derive(Debug, Clone, Copy)]
pub struct Reply(pub ThreadId);

impl Reply {
    /// The scheme and path of a reply to a conversation: `mailo:reply/<id>`.
    pub const PREFIX: &'static str = "mailo:reply/";

    /// The conversation `uri` asks to reply to, or `None` for one that is not of ours.
    pub fn from_uri(uri: &str) -> Option<Reply> {
        thread_after(uri, Self::PREFIX).map(Reply)
    }
}

impl Ask for Reply {
    fn uri(&self) -> String {
        format!("{}{}", Self::PREFIX, self.0)
    }

    fn args(&self) -> Vec<String> {
        vec!["open".to_owned(), "--reply".to_owned(), self.0.to_string()]
    }

    fn account<'a>(&'a self, client: &'a Client) -> Answer<'a, Option<AccountId>> {
        Box::pin(account_of_thread(client, self.0))
    }

    fn kind(&self) -> Kind<'_> {
        Kind::Reply(self.0)
    }
}

/// A conversation archived by the window, as its Archive key does, with the toast and the Undo:
/// a banner's Archive button.
#[derive(Debug, Clone, Copy)]
pub struct Archive(pub ThreadId);

impl Archive {
    /// The scheme and path of an archive of a conversation: `mailo:archive/<id>`.
    pub const PREFIX: &'static str = "mailo:archive/";

    /// The conversation `uri` asks to archive, or `None` for one that is not of ours.
    pub fn from_uri(uri: &str) -> Option<Archive> {
        thread_after(uri, Self::PREFIX).map(Archive)
    }
}

impl Ask for Archive {
    fn uri(&self) -> String {
        format!("{}{}", Self::PREFIX, self.0)
    }

    fn args(&self) -> Vec<String> {
        vec![
            "open".to_owned(),
            "--archive".to_owned(),
            self.0.to_string(),
        ]
    }

    fn account<'a>(&'a self, client: &'a Client) -> Answer<'a, Option<AccountId>> {
        Box::pin(account_of_thread(client, self.0))
    }

    fn kind(&self) -> Kind<'_> {
        Kind::Archive(self.0)
    }
}

/// The inbox, in a Space that shows this account: a summary banner's click.
#[derive(Debug, Clone)]
pub struct Inbox(pub AccountId);

impl Inbox {
    /// The scheme and path of an account's inbox: `mailo:inbox/<account>`.
    pub const PREFIX: &'static str = "mailo:inbox/";

    /// The account whose inbox `uri` names, or `None` for one that is not an inbox of ours.
    pub fn from_uri(uri: &str) -> Option<Inbox> {
        AccountId::parse(uri.strip_prefix(Self::PREFIX)?)
            .ok()
            .map(Inbox)
    }
}

impl Ask for Inbox {
    fn uri(&self) -> String {
        format!("{}{}", Self::PREFIX, self.0.as_str())
    }

    fn args(&self) -> Vec<String> {
        vec!["open".to_owned(), "--inbox".to_owned(), self.0.to_string()]
    }

    fn account<'a>(&'a self, _client: &'a Client) -> Answer<'a, Option<AccountId>> {
        Box::pin(std::future::ready(Some(self.0.clone())))
    }

    fn kind(&self) -> Kind<'_> {
        Kind::Inbox(&self.0)
    }
}

/// The drafts, in a Space that shows this account: the click of a message not sent.
#[derive(Debug, Clone)]
pub struct Drafts(pub AccountId);

impl Drafts {
    /// The scheme and path of an account's drafts: `mailo:drafts/<account>`.
    pub const PREFIX: &'static str = "mailo:drafts/";

    /// The account whose drafts `uri` names, or `None` for one that is not drafts of ours.
    pub fn from_uri(uri: &str) -> Option<Drafts> {
        // A garbled account is no account's drafts.
        AccountId::parse(uri.strip_prefix(Self::PREFIX)?)
            .ok()
            .map(Drafts)
    }
}

impl Ask for Drafts {
    fn uri(&self) -> String {
        format!("{}{}", Self::PREFIX, self.0.as_str())
    }

    fn args(&self) -> Vec<String> {
        vec!["open".to_owned(), "--drafts".to_owned(), self.0.to_string()]
    }

    fn account<'a>(&'a self, _client: &'a Client) -> Answer<'a, Option<AccountId>> {
        Box::pin(std::future::ready(Some(self.0.clone())))
    }

    fn kind(&self) -> Kind<'_> {
        Kind::Drafts(&self.0)
    }
}

/// The composer, on what a `mailto:` link asks for.
#[derive(Debug, Clone)]
pub struct Mailto {
    text: String,
    link: MailtoUri,
}

impl Mailto {
    /// The link `text` says, or `None` when it is not a `mailto:` link.
    pub fn parse(text: &str) -> Option<Mailto> {
        text.parse().ok().map(|link| Mailto {
            text: text.to_owned(),
            link,
        })
    }

    /// What the link asks for.
    pub fn link(&self) -> &MailtoUri {
        &self.link
    }

    /// Save the draft the link asks for.
    ///
    /// From `account`, as the window's Compose does (`ui::ops::start_new`), else the first that
    /// sends: the composer shows who it is from and lets that be changed before anything is sent.
    pub async fn draft(
        &self,
        client: &Client,
        account: Option<AccountId>,
        now: jiff::Timestamp,
        writing: &mail_core::client::compose::Writing,
    ) -> Result<DraftId, String> {
        let account = match account {
            Some(account) => account,
            None => match client.compose().sending_accounts().await.into_iter().next() {
                Some((_, id)) => id,
                None => client.compose().account_for(None, writing).await?,
            },
        };
        client
            .compose()
            .draft_mailto(account, &self.link, now, writing)
            .await
            .map(|draft| draft.id)
            .map_err(String::from)
    }
}

impl Ask for Mailto {
    fn uri(&self) -> String {
        self.text.clone()
    }

    fn args(&self) -> Vec<String> {
        vec![self.text.clone()]
    }

    fn kind(&self) -> Kind<'_> {
        Kind::Mailto(self)
    }
}

/// The window itself, raised and left as it is: a bare `mailo`, the Dock icon clicked again.
#[derive(Debug, Clone, Copy)]
pub struct Raise;

impl Raise {
    /// What a request for the window alone says.
    pub const URI: &'static str = "mailo:activate";

    /// `Raise` for the one URI that asks for it.
    pub fn from_uri(uri: &str) -> Option<Raise> {
        (uri == Self::URI).then_some(Raise)
    }
}

impl Ask for Raise {
    fn uri(&self) -> String {
        Self::URI.to_owned()
    }

    fn args(&self) -> Vec<String> {
        Vec::new()
    }

    fn kind(&self) -> Kind<'_> {
        Kind::Raise
    }
}

/// The activation token a launcher, a notification click or a second launch handed over: what a
/// compositor wants to see before it lets a window that exists take the keyboard. Never empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivationToken(String);

impl ActivationToken {
    /// The token `text` says, or `None` for an empty one.
    pub fn new(text: impl Into<String>) -> Option<Self> {
        Some(text.into()).filter(|text| !text.is_empty()).map(Self)
    }

    /// The token as the UI kit's `focus_with_token` takes it.
    pub fn into_string(self) -> String {
        self.0
    }
}

/// What `uris` ask, the token on the first ask only: every one is for this window, and a token
/// is good once. A conversation of ours or a `mailto:` link is an ask; none among them is an ask
/// to raise the window.
pub fn opens_of(uris: &[String], mut token: Option<ActivationToken>) -> Vec<Open> {
    let mut opens: Vec<Open> = uris
        .iter()
        .filter_map(|uri| parse_uri(uri))
        .map(|ask| Open {
            ask,
            token: token.take(),
        })
        .collect();
    if opens.is_empty() {
        opens.push(Open {
            ask: std::sync::Arc::new(Raise),
            token,
        });
    }
    opens
}

#[cfg(test)]
mod tests;
