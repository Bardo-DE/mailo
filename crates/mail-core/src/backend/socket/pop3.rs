//! POP3 (RFC 1939): one maildrop, read whole or by its headers, with no folders and no flags.
//!
//! A session's commands are fixed before it connects, so each request is a connection of its own.
//! A message's number is good only within the session that listed it (RFC 1939 §7), while a request
//! is written with the numbers of an earlier one: whatever a number brings or deletes is checked
//! against the UIDL it must be.

use super::Line;
use super::drive::drive;
use crate::backend::{
    Action, Answer, Bytes, Depth, Did, Error, Got, Listing, Message, Named, Next, Page, Pull,
    Remote, Start,
};
use crate::net::time::Clock;
use crate::net::{NetError, Transport};
use crate::secrets::tokens::Token;
use crate::secrets::{Credential, TokenSource, UnusableCredential};
use jiff::Timestamp;
use mail_domain::{
    AccountCaps, AccountPlan, Endpoint, RemoteRef, SaslMech, Supported, SyncCursor, Tls,
};
use mail_proto::{Pop3Command, Pop3Reply, Pop3Session, ProtoError, SizeLimit};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio_util::sync::CancellationToken;

/// Whether deleting a message here removes the server's copy too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ServerCopies {
    /// The server keeps every message for as long as nothing else deletes it.
    #[default]
    Kept,
    Removable,
}

/// One account's maildrop.
pub(crate) struct Pop3 {
    server: Endpoint,
    username: String,
    sasl: Vec<SaslMech>,
    copies: ServerCopies,
    tokens: Arc<dyn TokenSource>,
    clock: Clock,
    known: Mutex<Known>,
}

/// What is known of the maildrop, from the last time it was asked.
struct Known {
    caps: AccountCaps,
    /// Its messages, oldest first. `None` until they are listed.
    listed: Option<Vec<Listed>>,
    /// A connection opened to see whether the server is there, for the next request.
    open: Option<Line>,
}

/// A message, and its number when it was listed.
#[derive(Debug, Clone)]
struct Listed {
    number: u32,
    uidl: String,
    size: Option<u64>,
}

impl std::fmt::Debug for Pop3 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pop3")
            .field("server", &self.server)
            .field("username", &self.username)
            .finish_non_exhaustive()
    }
}

impl Pop3 {
    /// The maildrop `plan` reads, believed to support `caps`, signing in with the password `tokens`
    /// gives.
    pub fn new(
        plan: &AccountPlan,
        caps: AccountCaps,
        copies: ServerCopies,
        tokens: Arc<dyn TokenSource>,
        clock: Clock,
    ) -> Result<Self, Error> {
        let server = plan
            .incoming
            .server()
            .ok_or_else(|| NetError::Unsupported("this account has no maildrop".to_owned()))?;
        Ok(Self {
            server: server.clone(),
            username: plan.username(),
            sasl: plan.sasl(),
            copies,
            tokens,
            clock,
            known: Mutex::new(Known {
                caps,
                listed: None,
                open: None,
            }),
        })
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        // Each field is replaced whole: a poisoned lock still holds a coherent value.
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn connect(&self) -> Result<Transport, Error> {
        let Endpoint { host, port, tls } = &self.server;
        Ok(Transport::connect(host, *port, *tls).await?)
    }

    /// Whether the server is there: connect to it, for the next request to go on.
    pub async fn reach(&self) -> Result<(), Error> {
        let transport = self.connect().await?;
        self.known().open = Some(Line {
            transport,
            since: self.clock.now(),
            greeted: false,
        });
        Ok(())
    }

    /// Run `commands` in a session of their own. Its replies, in order.
    async fn run(
        &self,
        commands: Vec<Pop3Command>,
        cancel: &CancellationToken,
    ) -> Result<Vec<Pop3Reply>, Error> {
        let Credential::Password(password) = self.tokens.current(Token::Incoming).await? else {
            return Err(UnusableCredential::NotAPasswordOrToken.into());
        };
        let session = Pop3Session::new(
            self.username.clone(),
            password.expose().to_owned(),
            commands,
        )?;
        let mut session = match self.server.tls {
            Tls::StartTlsRequired => {
                session.with_starttls(self.server.host.clone(), self.server.port)
            }
            _ => session,
        };
        let now = self.clock.now();
        let open = self.known().open.take().filter(|line| line.fresh(now));
        let mut transport = match open {
            Some(line) => line.transport,
            None => self.connect().await?,
        };
        drive(&mut session, &mut transport, cancel).await
    }

    /// `commands`, signed in first.
    fn signed_in(&self, commands: impl IntoIterator<Item = Pop3Command>) -> Vec<Pop3Command> {
        sign_in(&self.sasl).into_iter().chain(commands).collect()
    }

    /// Ask what the maildrop holds: every message, oldest first.
    async fn list(&self, cancel: &CancellationToken) -> Result<Vec<Listed>, Error> {
        let commands = self.signed_in([Pop3Command::Stat, Pop3Command::Uidl, Pop3Command::List]);
        let replies = self.run(commands, cancel).await?;
        let mut sizes = HashMap::new();
        for reply in &replies {
            if let Pop3Reply::List(rows) = reply {
                sizes.extend(rows.iter().map(|row| (row.number, row.octets)));
            }
        }
        let numbers = numbers(&replies)?;
        let mut once = HashSet::new();
        let listed: Vec<Listed> = numbers
            .into_iter()
            .filter(|(_, uidl)| once.insert(uidl.clone()))
            .map(|(number, uidl)| Listed {
                number,
                uidl,
                size: sizes.get(&number).copied(),
            })
            .collect();
        self.known().listed = Some(listed.clone());
        Ok(listed)
    }

    /// Each of `wanted` that was in the maildrop when it was last listed, in the order asked.
    async fn numbered(
        &self,
        wanted: &[RemoteRef],
        cancel: &CancellationToken,
    ) -> Result<Vec<Listed>, Error> {
        let known = self.known().listed.clone();
        let listed = match known {
            Some(listed) => listed,
            None => self.list(cancel).await?,
        };
        let by_uidl: HashMap<&str, &Listed> =
            listed.iter().map(|at| (at.uidl.as_str(), at)).collect();
        Ok(wanted
            .iter()
            .filter_map(|remote| match remote {
                RemoteRef::Pop { uidl } => by_uidl.get(uidl.as_str()).map(|at| (*at).clone()),
                _ => None,
            })
            .collect())
    }

    /// Which of `wanted` were in the maildrop when it was last listed.
    pub fn holds(&self, wanted: Vec<RemoteRef>) -> Vec<RemoteRef> {
        let known = self.known();
        let listed: HashSet<&str> = known
            .listed
            .iter()
            .flatten()
            .map(|at| at.uidl.as_str())
            .collect();
        wanted
            .into_iter()
            .filter(|remote| matches!(remote, RemoteRef::Pop { uidl } if listed.contains(uidl.as_str())))
            .collect()
    }

    async fn fetched(
        &self,
        wanted: &[RemoteRef],
        depth: Depth,
        cancel: &CancellationToken,
    ) -> Result<Vec<Message>, Error> {
        let whole = match depth {
            // The server keeps no state.
            Depth::State => return Ok(Vec::new()),
            Depth::Whole => true,
            // `RETR` marks a message read in the person's webmail, so it does not stand in for a
            // `TOP` the server lacks.
            Depth::Headers { .. } if !self.known().caps.top.usable() => {
                return Err(ProtoError::Unsupported(
                    "TOP is unavailable, and RETR would mark the message read".to_owned(),
                )
                .into());
            }
            Depth::Headers { .. } => false,
        };
        let asked = self.numbered(wanted, cancel).await?;
        if asked.is_empty() {
            return Ok(Vec::new());
        }
        // The maildrop is listed again in the same session, so a number that names another message
        // now, after some other client deleted mail, is known for what it is.
        let commands = [Pop3Command::Uidl]
            .into_iter()
            .chain(asked.iter().map(|at| {
                if whole {
                    Pop3Command::Retr(at.number)
                } else {
                    Pop3Command::Top(at.number, 0)
                }
            }));
        let replies = self.run(self.signed_in(commands), cancel).await?;
        let now = numbers(&replies)?;
        let brought = replies.into_iter().filter_map(|reply| match reply {
            Pop3Reply::Headers(raw) => Some(Bytes::Headers(raw)),
            Pop3Reply::Retrieved(raw) => Some(Bytes::Whole(raw)),
            _ => None,
        });
        Ok(asked
            .into_iter()
            .zip(brought)
            .filter(|(at, _)| now.get(&at.number) == Some(&at.uidl))
            .map(|(at, bytes)| Message {
                remote: RemoteRef::Pop { uidl: at.uidl },
                bytes,
                seen: None,
                size: at.size,
            })
            .collect())
    }

    /// Remove the server's copies of `remotes`. Each number is checked before it is marked, and a
    /// server removes what was marked only at `QUIT` (RFC 1939 §6), so a session that finds one
    /// naming another message fails before it and removes nothing. One not listed is not there to
    /// remove.
    async fn remove(&self, remotes: &[RemoteRef], cancel: &CancellationToken) -> Result<(), Error> {
        let going = self.numbered(remotes, cancel).await?;
        if going.is_empty() {
            return Ok(());
        }
        let marked = going.into_iter().flat_map(|Listed { number, uidl, .. }| {
            [
                Pop3Command::Check { number, uidl },
                Pop3Command::Dele(number),
            ]
        });
        let commands = self.signed_in(marked.chain([Pop3Command::Quit]));
        let replies = self.run(commands, cancel).await?;
        // Stopped before `QUIT`, the server removed nothing.
        match replies.last() {
            Some(Pop3Reply::Quit(_)) => Ok(()),
            _ => Err(Error::Cancelled),
        }
    }
}

impl Pull for Pop3 {
    /// What the server supports, asked before signing in and after: the two answers may differ
    /// (RFC 2449), and the second describes the sessions that read mail.
    fn folders<'a>(
        &'a self,
        _: Option<&'a str>,
        cancel: &'a CancellationToken,
        now: Timestamp,
    ) -> Answer<'a, Result<Option<Listing>, Error>> {
        Box::pin(async move {
            let commands = [Pop3Command::Capa]
                .into_iter()
                .chain(self.signed_in([Pop3Command::Capa]))
                .collect();
            let replies = self.run(commands, cancel).await?;
            let mut known = self.known();
            for reply in &replies {
                // One that has no `CAPA` leaves what was believed: it may have `TOP` all the same,
                // and guessing that it does is how a first sync marks a mailbox read.
                if let Pop3Reply::Capabilities(lines) = reply {
                    known.caps.top = supported(lines, "TOP");
                    known.caps.pipelining = supported(lines, "PIPELINING");
                }
            }
            known.caps.observed_at = now;
            Ok(Some(Listing {
                folders: None,
                caps: known.caps.clone(),
                send_limit: SizeLimit::Absent,
                version: None,
            }))
        })
    }

    /// The whole maildrop, whatever is asked from: POP3 has no way to ask for less. How many it
    /// holds says whether any held here has left it.
    fn page<'a>(
        &'a self,
        _: &'a str,
        _: Start<'a>,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Page, Error>> {
        Box::pin(async move {
            let listed = self.list(cancel).await?;
            let mut page = Page::only(Next::End {
                cursor: SyncCursor::Pop,
                holds: Some(listed.len() as u64),
            });
            page.named = listed
                .into_iter()
                .rev()
                .map(|Listed { uidl, size, .. }| Named {
                    remote: RemoteRef::Pop { uidl },
                    size,
                })
                .collect();
            Ok(page)
        })
    }

    fn fetch<'a>(
        &'a self,
        wanted: &'a [RemoteRef],
        depth: Depth,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Got<Message>> {
        Box::pin(async move {
            match self.fetched(wanted, depth, cancel).await {
                Ok(got) => Got { got, end: Ok(()) },
                Err(e) => Got::none(e),
            }
        })
    }
}

impl Remote for Pop3 {
    /// The maildrop holds messages and nothing about them, so a change made here is whole here.
    /// Deleting is too, unless the account removes the server's copies: the store keeps the UIDL of
    /// what was destroyed, so it is not downloaded again.
    fn carry_out<'a>(
        &'a self,
        action: Action,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Got<Did>> {
        Box::pin(async move {
            let done = match action {
                Action::Destroy { remotes } if self.copies == ServerCopies::Removable => {
                    self.remove(&remotes, cancel).await
                }
                Action::Append { .. } => Err(unable("store a message")),
                Action::Folder(_) => Err(unable("change a folder: it has one mailbox")),
                Action::Flags { .. }
                | Action::Hue { .. }
                | Action::Keyword { .. }
                | Action::Role { .. }
                | Action::Labels { .. }
                | Action::File { .. }
                | Action::Copy { .. }
                | Action::Expunge { .. }
                | Action::Destroy { .. }
                | Action::Draft { .. } => Ok(()),
            };
            done.map_or_else(Got::none, |()| Got::nothing())
        })
    }
}

fn unable(what: &str) -> Error {
    ProtoError::Unsupported(format!("POP3 cannot {what}")).into()
}

/// The commands that sign in, given the mechanisms the account may use.
fn sign_in(sasl: &[SaslMech]) -> Vec<Pop3Command> {
    if sasl.contains(&SaslMech::Plain) {
        vec![Pop3Command::AuthPlain]
    } else {
        // The one every server has, and the only one some do.
        vec![Pop3Command::User, Pop3Command::Pass]
    }
}

/// The UIDL each number names.
type Uidls = BTreeMap<u32, String>;

/// The UIDL each number names, in the session that gave `replies`. One stopped part way finishes
/// with the replies it had, and with no listing among them says nothing of what the maildrop holds:
/// never that it is empty.
fn numbers(replies: &[Pop3Reply]) -> Result<Uidls, Error> {
    replies
        .iter()
        .find_map(|reply| match reply {
            Pop3Reply::Uidl(rows) => Some(
                rows.iter()
                    .map(|row| (row.number, row.uidl.clone()))
                    .collect(),
            ),
            _ => None,
        })
        .ok_or(Error::Cancelled)
}

/// Whether a `CAPA` listing names `name`.
fn supported(lines: &[String], name: &str) -> Supported {
    let named = |line: &String| line.split_whitespace().next() == Some(name);
    if lines.iter().any(named) {
        Supported::Yes
    } else {
        Supported::Absent
    }
}

#[cfg(test)]
mod tests;
