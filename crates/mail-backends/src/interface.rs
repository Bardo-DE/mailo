//! The interfaces a protocol implements, and the values that cross them.

use crate::Error;
use jiff::Timestamp;
use mail_domain::{
    AccountCaps, DeliveryReport, Filter, Folder, FolderWork, Hue, LabelId, MailboxRole, Membership,
    PartTree, ReadState, RemoteRef, ReplyMark, Section, Star, SyncCursor, SystemFlag, Vacation,
};
use mail_logic::draft_copy::{Listed, Written};
use mail_proto::{SizeLimit, Storage};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use tokio_util::sync::CancellationToken;

/// A boxed future: which protocol an account speaks is known only when it runs.
pub type Answer<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// How far something got before it ended, and how it ended: what was done is told even when the
/// rest failed.
#[derive(Debug)]
pub struct Got<T> {
    pub got: Vec<T>,
    pub end: Result<(), Error>,
}

impl<T> Got<T> {
    /// All of it done, and nothing to tell.
    pub fn nothing() -> Self {
        Self {
            got: Vec::new(),
            end: Ok(()),
        }
    }

    pub fn none(error: Error) -> Self {
        Self {
            got: Vec::new(),
            end: Err(error),
        }
    }
}

/// The account's folders, as the server lists them.
#[derive(Debug, Clone)]
pub struct Listing {
    /// `None` where the server has one mailbox and no folders to list.
    pub folders: Option<Vec<Folder>>,
    pub caps: AccountCaps,
    /// The largest message the server takes, where this server is the one that sends.
    pub send_limit: SizeLimit,
    /// Names this listing, to ask later whether it still stands. `None` where the server has no
    /// such name.
    pub version: Option<String>,
}

/// Where a page starts.
#[derive(Debug, Clone, Copy)]
pub enum Start<'a> {
    /// List everything the server holds, from the first.
    Beginning,
    /// What changed since a cursor this backend gave.
    Since(&'a SyncCursor),
    /// The listing under way, from where its last page ended.
    Onward(&'a str),
}

/// What the server says of one message now.
#[derive(Debug, Clone)]
pub struct Seen {
    pub remote: RemoteRef,
    pub read: ReadState,
    pub star: Star,
    /// `None` where the server keeps no colours: what is held here stands.
    pub hue: Option<Hue>,
    /// Whether it has each reply mark the server can speak to. A mark not listed stands as held
    /// here.
    pub marks: Vec<(ReplyMark, Membership)>,
    /// Every label it has, not only those added. `None` where the server keeps no labels: what is
    /// held here stands.
    pub labels: Option<Vec<String>>,
    /// Where it is filed. `None` where only the folder it is in says so.
    pub role: Option<MailboxRole>,
    /// The server's own name for its conversation, where it says one apart from the headers.
    pub thread: Option<String>,
}

/// How much of a message is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    /// Its flags, labels and filing alone.
    State,
    /// Its headers. `or_whole` lets the backend answer with all of it where the server gives no
    /// headers apart; without it such a message is left out.
    Headers { or_whole: bool },
    /// The whole message.
    Whole,
}

/// A message's bytes.
#[derive(Debug, Clone)]
pub enum Bytes {
    None,
    Headers(Vec<u8>),
    Whole(Vec<u8>),
}

/// One message, as deep as was asked.
#[derive(Debug, Clone)]
pub struct Message {
    pub remote: RemoteRef,
    pub bytes: Bytes,
    /// Its state, unless the server was asked for its bytes alone.
    pub seen: Option<Seen>,
    /// How large it is whole, where the server says without giving it.
    pub size: Option<u64>,
}

/// A message the server holds, by address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub remote: RemoteRef,
    /// How large it is whole, where the listing says.
    pub size: Option<u64>,
}

impl From<RemoteRef> for Named {
    fn from(remote: RemoteRef) -> Self {
        Self { remote, size: None }
    }
}

/// One page of what the server says. Good on its own: it is saved before the next is asked for.
#[derive(Debug)]
pub struct Page {
    /// Messages, held here or not, whose state the server gave.
    pub seen: Vec<Seen>,
    /// Messages the server holds, newest first: the caller asks for those it lacks.
    pub named: Vec<Named>,
    /// Messages the page brought itself, headers and all, held here or not.
    pub came: Vec<Message>,
    pub gone: Vec<RemoteRef>,
    pub next: Next,
}

impl Page {
    /// Nothing but what follows.
    pub fn only(next: Next) -> Self {
        Self {
            seen: Vec::new(),
            named: Vec::new(),
            came: Vec::new(),
            gone: Vec::new(),
            next,
        }
    }
}

/// What follows a page.
#[derive(Debug)]
pub enum Next {
    /// More changes. The cursor is good to keep as it is.
    Since(SyncCursor),
    /// More of a listing, which means nothing until its last page.
    Onward(String),
    /// Nothing more. `holds` is how many messages the server has, where it says.
    End {
        cursor: SyncCursor,
        holds: Option<u64>,
    },
    /// The cursor asked from is one the server no longer knows: start from the beginning.
    Expired,
}

/// Reading an account.
pub trait Pull: Send + Sync {
    /// The folders, or `None` when `known` still names them.
    fn folders<'a>(
        &'a self,
        known: Option<&'a str>,
        cancel: &'a CancellationToken,
        now: Timestamp,
    ) -> Answer<'a, Result<Option<Listing>, Error>>;

    /// One page of `mailbox`.
    fn page<'a>(
        &'a self,
        mailbox: &'a str,
        start: Start<'a>,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Page, Error>>;

    /// The messages at `wanted`, in no set order. One the server no longer has is left out.
    fn fetch<'a>(
        &'a self,
        wanted: &'a [RemoteRef],
        depth: Depth,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Got<Message>>;
}

/// What left a folder.
#[derive(Debug)]
pub struct Gone {
    pub gone: Vec<RemoteRef>,
    /// What changed on those still there, where the server said that too.
    pub seen: Vec<Seen>,
    /// Where the folder stands now, where the server said.
    pub cursor: Option<SyncCursor>,
}

/// Asking again about mail held here, for a server whose pages say only what is new.
pub trait Recheck: Send + Sync {
    /// The state of the messages of `mailbox`: of those changed since `since` where the server
    /// can say which did, of all of them where it cannot.
    fn states<'a>(
        &'a self,
        mailbox: &'a str,
        since: Option<&'a SyncCursor>,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Page, Error>>;

    /// Which of `held` are no longer in `mailbox`, last looked at when it stood at `since`.
    fn gone<'a>(
        &'a self,
        mailbox: &'a str,
        held: &'a [RemoteRef],
        since: Option<&'a SyncCursor>,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Gone, Error>>;
}

/// Fetching a message a part at a time.
pub trait Parts: Send + Sync {
    /// How each message is made up. One the server cannot describe is left out.
    fn trees<'a>(
        &'a self,
        remotes: &'a [RemoteRef],
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Vec<(RemoteRef, PartTree)>, Error>>;

    /// `sections` of one message, by name and as the server sent them: still encoded.
    fn sections<'a>(
        &'a self,
        remote: &'a RemoteRef,
        sections: Vec<Section>,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<HashMap<String, Vec<u8>>, Error>>;
}

/// One thing to do on the server, whole: bytes and not a name for them.
#[derive(Debug, Clone)]
pub enum Action {
    Flags {
        remotes: Vec<RemoteRef>,
        read: Option<ReadState>,
        star: Option<Star>,
    },
    Hue {
        remotes: Vec<RemoteRef>,
        hue: Hue,
    },
    Keyword {
        remotes: Vec<RemoteRef>,
        keyword: mail_domain::receipt::Keyword,
        /// Put on, or taken off.
        membership: mail_domain::Membership,
    },
    /// File under a role.
    Role {
        remotes: Vec<RemoteRef>,
        role: MailboxRole,
    },
    Labels {
        remotes: Vec<RemoteRef>,
        add: Vec<String>,
        remove: Vec<String>,
    },
    File {
        remotes: Vec<RemoteRef>,
        folder: String,
    },
    Copy {
        remotes: Vec<RemoteRef>,
        folder: String,
    },
    /// Destroy those in the Trash alone; leave the rest.
    Expunge {
        remotes: Vec<RemoteRef>,
    },
    /// Destroy all of them, or refuse when one is outside Trash and Junk.
    Destroy {
        remotes: Vec<RemoteRef>,
    },
    Append {
        folder: String,
        flags: Vec<SystemFlag>,
        date: Option<Timestamp>,
        raw: Vec<u8>,
    },
    /// Remove from `folder` every copy of the draft `message_id` names: a removal queued before
    /// copies were linked, each of which is now removed by [`Drafts::remove`].
    DropDraft {
        folder: String,
        message_id: String,
    },
    Folder(FolderWork),
}

impl Action {
    /// The messages it is on. `None` for one on no message the server holds yet.
    pub fn remotes_mut(&mut self) -> Option<&mut Vec<RemoteRef>> {
        match self {
            Self::Flags { remotes, .. }
            | Self::Hue { remotes, .. }
            | Self::Keyword { remotes, .. }
            | Self::Role { remotes, .. }
            | Self::Labels { remotes, .. }
            | Self::File { remotes, .. }
            | Self::Copy { remotes, .. }
            | Self::Expunge { remotes }
            | Self::Destroy { remotes } => Some(remotes),
            Self::Append { .. } | Self::DropDraft { .. } | Self::Folder(_) => None,
        }
    }
}

/// One thing the server did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Did {
    /// The change is on the server, or the message is gone and nothing is left to change.
    Changed(RemoteRef),
    /// The message is at another address now.
    Moved { from: RemoteRef, to: RemoteRef },
    /// The message was moved, into the folder `into`, and the server did not say to which
    /// address: a sync of that folder finds it.
    Lost {
        from: RemoteRef,
        into: Option<String>,
    },
    /// The message is at another address as well.
    Copied { from: RemoteRef, to: RemoteRef },
    /// An upload is on the server, here if it said where.
    Kept(Option<RemoteRef>),
}

/// Changing an account.
pub trait Remote: Send + Sync {
    /// `action` as the pieces the server is asked for one after another, so that a caller can
    /// write down what came of each before the next. Whole where it is asked for at once.
    fn pieces(&self, action: Action) -> Vec<Action> {
        vec![action]
    }

    /// The server's Drafts folder, where it keeps copies of drafts a client can follow.
    fn drafts(&self) -> Option<&dyn Drafts> {
        None
    }

    /// Do `action`. [`Got::got`] is what the server did, whole or not.
    ///
    /// Never dropped part way by the caller: `cancel` is how it is stopped, so that what it had
    /// done is still told.
    fn carry_out<'a>(
        &'a self,
        action: Action,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Got<Did>>;
}

/// What a Drafts folder holds, whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftFolder {
    /// IMAP's `UIDVALIDITY`, which says whether an address kept here still names what it did.
    /// `None` where an address is never given to another message.
    pub uidvalidity: Option<u32>,
    /// Only what the server holds as a draft, and not what it is in the middle of sending.
    /// [`Listed::message_id`] is `None` where the listing does not say it: see
    /// [`Drafts::describe`].
    pub drafts: Vec<Listed>,
}

/// What came of putting a copy up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Put {
    /// It is there: at this address, as this writing of it, where the server said.
    Kept(Option<(RemoteRef, Option<String>)>),
    /// Nothing was sent: this server cannot keep drafts safely.
    NotDone,
}

/// What came of removing a copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removed {
    /// It is not in the folder any more.
    Gone,
    /// It is left where it is: it was written again since, is no longer a draft, or is not one
    /// this server lets this client remove. The next listing says which.
    Stays,
}

/// A copy, and its `Message-ID` where it has one.
pub type Described = (RemoteRef, Option<String>);

/// A server's Drafts folder, as copies of drafts are kept in it. Which copy goes up, and which is
/// removed when, is [`mail_logic::draft_copy`]'s and the caller's.
pub trait Drafts: Send + Sync {
    /// Everything in `folder`. `None` where this server cannot be asked safely, so nothing is to
    /// be decided. A listing that does not come whole is an error.
    fn list<'a>(
        &'a self,
        folder: &'a str,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Option<DraftFolder>, Error>>;

    /// The `Message-ID`, without angle brackets, of each of `remotes`, for a listing that does
    /// not say them.
    fn describe<'a>(
        &'a self,
        _remotes: Vec<RemoteRef>,
        _cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Vec<Described>, Error>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// The copy at `remote`, whole. `None` where it has gone since it was listed.
    fn read<'a>(
        &'a self,
        remote: &'a RemoteRef,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Option<Vec<u8>>, Error>>;

    /// Put `raw`, whose `Message-ID` is `message_id`, in `folder` as a new draft. Nothing is
    /// removed by it.
    fn put<'a>(
        &'a self,
        folder: &'a str,
        message_id: &'a str,
        raw: Vec<u8>,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Put, Error>>;

    /// Remove the copy at `remote`, if it is still the writing `version` names. `written` says
    /// whether this client put it there.
    fn remove<'a>(
        &'a self,
        remote: &'a RemoteRef,
        version: Option<&'a str>,
        written: Written,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Removed, Error>>;
}

/// One message to send, and its envelope.
#[derive(Debug, Clone)]
pub struct Letter {
    pub raw: Vec<u8>,
    pub mail_from: String,
    pub rcpt_to: Vec<String>,
    pub delivery: DeliveryReport,
}

/// Sending. Apart from [`Remote`], because an account may send through another server than the
/// one it reads: SMTP or Graph beside IMAP.
pub trait Submit: Send + Sync {
    /// Hand `letter` over. Answers where the server filed its copy, if it filed one and said.
    fn submit<'a>(
        &'a self,
        letter: Letter,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Option<RemoteRef>, Error>>;

    /// The largest message the server has said it takes, so far.
    fn takes(&self) -> Answer<'_, SizeLimit> {
        Box::pin(async { SizeLimit::Absent })
    }

    /// Nothing more is to be sent for now: let go of what was kept open for the next.
    fn finish(&self) -> Answer<'_, ()> {
        Box::pin(async {})
    }
}

/// What a search of the server found.
#[derive(Debug)]
pub enum Hits {
    /// It cannot be asked faithfully, and was not sent.
    Unsaid(mail_proto::search::Unsaid),
    /// The first of them, each with what the search itself said of it, and how many there are in
    /// all: at least that many, where the server does not count.
    Found { found: Vec<Message>, total: u64 },
}

pub trait Search: Send + Sync {
    /// `filter` holds no date counted back from today: the caller has fixed those.
    fn search<'a>(
        &'a self,
        filter: &'a Filter,
        labels: &'a [(LabelId, String)],
        most: usize,
    ) -> Answer<'a, Result<Hits, Error>>;
}

/// What ended a wait on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heard {
    News,
    /// It ended with nothing said; ask again at the interval.
    Nothing,
}

pub trait Push: Send + Sync {
    /// Wait for a change since `since`. Dropping it stops it.
    fn hear<'a>(&'a self, since: Option<&'a SyncCursor>) -> Answer<'a, Result<Heard, Error>>;
}

pub trait Quota: Send + Sync {
    /// `None` when the server keeps no quota for the account.
    fn quota(&self) -> Answer<'_, Result<Option<Storage>, Error>>;
}

pub trait AutoReply: Send + Sync {
    /// Make the reply `vacation`, or switch it off for `None`.
    fn reply<'a>(
        &'a self,
        vacation: Option<&'a Vacation>,
        now: Timestamp,
    ) -> Answer<'a, Result<(), Error>>;
}

/// An address book on a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundBook {
    pub url: String,
    /// The server's name for it, where it gives one.
    pub name: Option<String>,
}

/// Which way the changes to an address book were learned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// What changed since the stored token.
    Incremental,
    /// Every card, and a first token.
    Full,
    /// Every card's etag, compared with the ones held.
    Etags,
}

/// What the server says an address book holds, or what changed in it. A card is known by its
/// URL.
#[derive(Debug)]
pub struct BookChanges {
    /// Cards present, with their etags where given.
    pub members: Vec<(String, Option<String>)>,
    /// Cards the server says went.
    pub removed: Vec<String>,
    /// Cards the server could not report on this time. They are neither changed nor gone.
    pub unreadable: Vec<String>,
    /// Whether `members` is everything, so that anything held and not listed went too.
    pub complete: bool,
    /// What to ask from the next time.
    pub token: Option<String>,
    pub how: How,
}

/// A card as the server has it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardCopy {
    pub url: String,
    pub etag: Option<String>,
    /// Its vCard, or `None` where the server says it is not there.
    pub text: Option<String>,
}

/// How writing a card went, where the server answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardPut {
    /// Stored. The new etag when the server said it; one that changed what it stored may leave
    /// it out.
    Stored(Option<String>),
    /// The card changed on the server since its etag was read. Nothing was written.
    Changed,
    /// The server does not take it, with this HTTP status.
    Refused(u16),
}

/// How deleting a card went, where the server answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardDelete {
    /// It is not there any more.
    Deleted,
    /// The card changed on the server since its etag was read. Nothing was deleted.
    Changed,
    /// The server does not do it, with this HTTP status.
    Refused(u16),
}

/// Address books. An account may keep them on another server than its mail.
pub trait Books: Send + Sync {
    /// Every address book reachable from the address a person typed.
    fn find<'a>(&'a self, start: &'a str) -> Answer<'a, Result<Vec<FoundBook>, Error>>;

    /// What changed in `book` since the token `since`; everything, with none.
    fn changes<'a>(
        &'a self,
        book: &'a str,
        since: Option<&'a str>,
    ) -> Answer<'a, Result<BookChanges, Error>>;

    /// Whether `book` says it takes vCard 4.0 (`supported-address-data`, RFC 6352 §6.2.2). One
    /// that does not say takes 3.0, which every server must.
    fn takes_v4<'a>(&'a self, book: &'a str) -> Answer<'a, Result<bool, Error>>;

    /// The cards of `book` at `wanted`.
    fn cards<'a>(
        &'a self,
        book: &'a str,
        wanted: &'a [String],
    ) -> Answer<'a, Result<Vec<CardCopy>, Error>>;

    /// Replace the card at `url` if it still has `etag`; whatever it has, with none.
    fn put<'a>(
        &'a self,
        url: &'a str,
        etag: Option<&'a str>,
        vcard: String,
    ) -> Answer<'a, Result<CardPut, Error>>;

    /// Make a card at `url`, where there is none. [`CardPut::Changed`] when something is there.
    fn create<'a>(&'a self, url: &'a str, vcard: String) -> Answer<'a, Result<CardPut, Error>>;

    /// Delete the card at `url` if it still has `etag`; whatever it has, with none. A card
    /// already gone is [`CardDelete::Deleted`].
    fn delete<'a>(
        &'a self,
        url: &'a str,
        etag: Option<&'a str>,
    ) -> Answer<'a, Result<CardDelete, Error>>;
}
