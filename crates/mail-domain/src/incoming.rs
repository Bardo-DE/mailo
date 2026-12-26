//! What an account's incoming protocol can do, and where its server is.
//!
//! [`Incoming`] is the stored name of a protocol and stays an enum. The questions callers ask of
//! it that have a plain answer, whether it has a server, can search, can say how much storage is
//! used, are answered here once, in [`Incoming::caps`], so no caller lists protocols to ask.

use crate::account::{Endpoint, Incoming};
use crate::{AccountCaps, ArchiveMeans};

/// What an incoming protocol can do. A plain table: one row per protocol, built by
/// [`Incoming::caps`].
///
/// What the protocol *does*, signing in and fetching and searching, is the engines' business;
/// this holds only the facts about it a caller reads to decide whether to ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    /// What to call the protocol where a refusal names it: "IMAP", "POP3", "local mail".
    pub name: &'static str,
    /// Mail comes from a server. Only [`Incoming::Local`] has none: it keeps its mail on this
    /// computer, so it is never synced, never waited on and never sent from.
    pub has_server: bool,
    /// The account lists folders. POP3 has one mailbox and local folders have no server to
    /// list them from.
    pub lists_folders: bool,
    /// A search can be sent to the server.
    pub searchable: bool,
    /// The server can say how much storage is used.
    pub has_quota: bool,
    /// The server can be waited on for new mail (IMAP `IDLE`, JMAP push).
    pub pushes: bool,
    /// One message can be fetched on its own, without a sync.
    pub fetches_one: bool,
    /// Mailboxes are folders under an inbox that every listing has, which a sync follows. JMAP's
    /// are labels on mail fetched whole.
    pub folder_tree: bool,
    /// The client writes to the server's mailboxes: uploads a message into one (`APPEND`) and
    /// rewrites them.
    pub writes_mailboxes: bool,
    /// The server keeps the copies of drafts the client uploads to it.
    pub server_drafts: bool,
    /// The server keeps a message only until a client that holds it removes it, so when that is
    /// done is the person's to choose.
    pub removes_from_server: bool,
    /// New mail is told of through a relay the person names, having no connection to wait on.
    pub relayed: bool,
}

/// Where a server keeps a message that is filed, which says what may be filed under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filing {
    /// The server has no notion of it: a message is filed on this computer alone.
    Here,
    /// Gmail over IMAP: a folder there is a label, and naming a new one makes it.
    GmailLabels,
    /// Folders the server lists, and no other.
    Folders,
}

impl Filing {
    /// How the server of an account on `incoming`, last seen able to do `caps`, files. A JMAP server
    /// that names no archive is seen with Gmail's capabilities and is not Gmail, which is why this
    /// asks both.
    pub fn of(incoming: &Incoming, caps: &AccountCaps) -> Filing {
        match (&caps.archive, incoming) {
            (ArchiveMeans::LocalOnly, _) => Filing::Here,
            (ArchiveMeans::DropInbox, Incoming::Imap(_)) => Filing::GmailLabels,
            (ArchiveMeans::DropInbox | ArchiveMeans::MoveToFolder(_), _) => Filing::Folders,
        }
    }
}

impl Incoming {
    /// What this protocol can do.
    pub const fn caps(&self) -> Caps {
        match self {
            Self::Imap(_) => Caps {
                name: "IMAP",
                has_server: true,
                lists_folders: true,
                searchable: true,
                has_quota: true,
                pushes: true,
                fetches_one: true,
                folder_tree: true,
                writes_mailboxes: true,
                server_drafts: true,
                removes_from_server: false,
                relayed: false,
            },
            Self::Pop3 { .. } => Caps {
                name: "POP3",
                has_server: true,
                lists_folders: false,
                searchable: false,
                has_quota: false,
                pushes: false,
                fetches_one: false,
                folder_tree: false,
                writes_mailboxes: false,
                server_drafts: false,
                removes_from_server: true,
                relayed: false,
            },
            Self::Local => Caps {
                name: "local mail",
                has_server: false,
                lists_folders: false,
                searchable: false,
                has_quota: false,
                pushes: false,
                fetches_one: false,
                folder_tree: false,
                writes_mailboxes: false,
                server_drafts: false,
                removes_from_server: false,
                relayed: false,
            },
            Self::Graph => Caps {
                name: "Microsoft Graph",
                has_server: true,
                lists_folders: true,
                searchable: true,
                has_quota: false,
                pushes: false,
                fetches_one: true,
                folder_tree: true,
                writes_mailboxes: false,
                server_drafts: true,
                removes_from_server: false,
                relayed: true,
            },
            Self::Jmap { .. } => Caps {
                name: "JMAP",
                has_server: true,
                lists_folders: true,
                searchable: true,
                has_quota: true,
                pushes: true,
                fetches_one: true,
                folder_tree: false,
                writes_mailboxes: false,
                server_drafts: true,
                removes_from_server: false,
                relayed: false,
            },
        }
    }

    /// The socket server mail is fetched from: IMAP's or POP3's. `None` for local folders, and
    /// for Graph and JMAP, which are HTTPS to a fixed host or a session URL and have no host and
    /// port of the plan's own to open.
    pub fn server(&self) -> Option<&Endpoint> {
        match self {
            Self::Imap(endpoint) | Self::Pop3 { endpoint, .. } => Some(endpoint),
            Self::Local | Self::Graph | Self::Jmap { .. } => None,
        }
    }

    /// The host of [`Self::server`].
    pub fn host(&self) -> Option<&str> {
        self.server().map(|server| server.host.as_str())
    }

    /// The host mail is served from: [`Self::host`], or for JMAP the host of its session URL,
    /// lowercased and without its port, any user part, or the brackets of an IPv6 address.
    ///
    /// `None` for Graph, whose host is Microsoft's and fixed, for local folders, and for a JMAP
    /// session that is not a URL with a host. The one reading of that URL: what names a
    /// provider, whose mail to believe and where a ManageSieve server is all ask this.
    pub fn served_from(&self) -> Option<String> {
        match self {
            Self::Jmap { session, .. } => session
                .host_str()
                .map(|host| host.trim_matches(['[', ']']).to_owned()),
            other => other.host().map(str::to_owned),
        }
    }
}
