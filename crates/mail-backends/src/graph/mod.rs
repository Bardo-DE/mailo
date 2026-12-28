//! Microsoft Graph over HTTPS: one signed-in user's mailbox, for reading, changing, searching and
//! sending.
//!
//! For a Microsoft 365 tenant that switched IMAP off. Graph rather than Exchange Web Services,
//! which Exchange Online retires from 2026-10-01.
//!
//! - **Folders** ([`pull`]) come from `GET /me/mailFolders` and each folder's `childFolders`, depth
//!   first and bounded. A folder's path is its display names joined by `/`, with the inbox called
//!   `INBOX` as everywhere else; Graph's ids are looked up from the path when a request needs
//!   one. The well-known folders (`inbox`, `sentitems`, `drafts`, `deleteditems`, `junkemail`,
//!   `archive`) are asked for by name, which is how their roles are found in any language.
//! - **Changes** are a delta query per folder. Its first request names the properties wanted;
//!   every later one is the `@odata.nextLink` or `@odata.deltaLink` Graph returned, kept as the
//!   folder's [`SyncCursor::Graph`](mail_domain::SyncCursor::Graph). An entry marked `@removed` has
//!   left the folder.
//! - **Headers** for the list are written ([`entry`]) from the delta's own properties — `From`,
//!   `To`, `Cc`, `Subject`, `Date`, `Message-ID`, and `In-Reply-To`/`References` from the MAPI
//!   properties Exchange keeps them in — so a page brings its messages with it.
//! - **Bodies** are `GET /me/messages/{id}/$value`: the message's own MIME, so everything
//!   downstream parses real RFC 5322 bytes.
//! - **Changes made here** ([`remote`]) go back as `PATCH isRead`, `PATCH flag`, `POST …/move` and
//!   `POST …/copy`. A move gives the message a new id, which the move's answer names; a copy is a
//!   new message with its own. A message reported as phishing is told to Microsoft too
//!   (`POST …/reportMessage`), which moves nothing.
//!
//! Labels stay on this computer. Outlook's categories look like labels and are not the thing
//! this client means by one: [`mail_domain::ServerLabels::Supported`] says a folder *is* a label,
//! which is Gmail's model and drives folder listing and filing. Categories would need a third
//! kind of server label, and syncing them is left for when one exists.
//!
//! Nothing is deleted for good but what the user deletes forever from Deleted Items or Junk
//! Email (a `permanentDelete` of each message). Expunging in general is refused, and so is
//! deleting a folder.
//!
//! Graph's change notifications are delivered to a public HTTPS webhook, which a desktop client
//! does not have, so an account that reads through Graph polls — every fifteen seconds, or slower
//! for a mailbox of many folders ([`mail_domain::presets::graph_poll_every`]). That is cheap
//! because a page that resumes asks the stored link and nothing else, and a delta with nothing to
//! report returns nothing. With a relay set, one that receives them and passes them on
//! ([`relay`]), new mail is heard as it arrives as well.

mod client;
mod contacts;
mod drafts;
mod entry;
mod error;
mod pull;
pub mod relay;
mod remote;
mod replies;
mod search;
mod send;
#[cfg(test)]
mod testing;

pub use client::Client;
pub use contacts::GraphContacts;
pub(crate) use drafts::SENDING;
pub use error::{Asked, GraphError, Refused};
pub use send::{CHUNK, Limits, MAX_MESSAGE, send_mime, send_mime_within};

use super::Error;
use mail_auth::TokenSource;
use mail_domain::{AccountCaps, AccountId, MailboxRole};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The inbox, by the name every protocol here gives it.
const INBOX: &str = "INBOX";

/// Graph's names for the folders a role lives in. Every mailbox answers to these, whatever
/// language its display names are in.
const WELL_KNOWN: [(&str, MailboxRole); 6] = [
    ("inbox", MailboxRole::Inbox),
    ("sentitems", MailboxRole::Sent),
    ("drafts", MailboxRole::Drafts),
    ("deleteditems", MailboxRole::Trash),
    ("junkemail", MailboxRole::Spam),
    ("archive", MailboxRole::Archive),
];

/// Graph's well-known folder for a role.
fn well_known(role: MailboxRole) -> &'static str {
    WELL_KNOWN
        .iter()
        .find(|(_, r)| *r == role)
        .map_or("inbox", |(name, _)| name)
}

/// One account's mailbox, reached through Graph.
pub struct Graph {
    account: AccountId,
    client: Client,
    known: Mutex<Known>,
}

/// What is known of the mailbox, from the last listing of its folders.
struct Known {
    caps: AccountCaps,
    /// Graph's id for each folder's path. Empty until they are listed.
    folders: HashMap<String, String>,
}

impl std::fmt::Debug for Graph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Graph")
            .field("account", &self.account)
            .field("client", &self.client)
            .finish_non_exhaustive()
    }
}

impl Graph {
    /// `account`'s mailbox, believed to support `caps`, at Graph's own address.
    pub fn new(
        account: AccountId,
        caps: AccountCaps,
        tokens: Arc<dyn TokenSource>,
    ) -> Result<Self, Error> {
        Ok(Self {
            account,
            client: Client::new(tokens)?,
            known: Mutex::new(Known {
                caps,
                folders: HashMap::new(),
            }),
        })
    }

    /// Ask `me` instead of Graph: a test's own listener.
    pub fn at(mut self, me: impl Into<String>) -> Self {
        self.client = self.client.at(me);
        self
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        // Replaced whole or not at all: a poisoned lock still holds a coherent value.
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Something this client will not ask of Graph. Nothing about it changes by trying again.
fn refused_here(what: &str) -> Error {
    GraphError::NotDone(what.to_owned()).into()
}
