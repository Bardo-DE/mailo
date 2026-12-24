//! Reading over IMAP: what is new by listing from a UID, what changed and what went each when
//! asked, and a large message by its parts.

use super::{Imap, by_mailbox};
use crate::backend::{
    Answer, Bytes, Depth, Error, Gone, Got, Listing, Message, Named, Next, Page, Parts, Pull,
    Recheck, Seen, Start,
};
use jiff::Timestamp;
use mail_domain::{
    AccountCaps, Condstore, FetchSince, Hue, Ingest, MailboxRef, PartTree, ProtoOp, ReadState,
    RemoteRef, Resync, Section, SpecialUse, Star, SyncCursor, UidValidity,
};
use mail_proto::{Backend, ProtoError, ProtoOutcome, SizeLimit};
use std::collections::{HashMap, HashSet};
use tokio_util::sync::CancellationToken;

impl<B: Backend + Send> Imap<B> {
    pub(super) fn mailbox(&self, path: &str) -> MailboxRef {
        MailboxRef {
            account: self.account.clone(),
            path: path.to_owned(),
        }
    }

    /// Ask the server what it supports, before signing in and after.
    pub async fn supports(&self, cancel: &CancellationToken) -> Result<AccountCaps, Error> {
        match self.run(ProtoOp::FetchCaps, None, cancel).await? {
            ProtoOutcome::Caps(caps) => Ok(*caps),
            _ => Err(unasked("a question of capabilities")),
        }
    }

    /// Ask `op`, answered by what the server says of messages.
    async fn state(&self, op: ProtoOp, cancel: &CancellationToken) -> Result<Ingest, Error> {
        match self.run(op, None, cancel).await? {
            ProtoOutcome::Ingested(ingest) => Ok(*ingest),
            _ => Err(unasked("a listing")),
        }
    }

    async fn fetched(
        &self,
        remotes: Vec<RemoteRef>,
        depth: Depth,
        cancel: &CancellationToken,
    ) -> Result<Vec<Message>, Error> {
        let whole = depth == Depth::Whole;
        let op = match depth {
            Depth::Whole => ProtoOp::FetchBody { remotes },
            Depth::Headers { .. } => ProtoOp::FetchHeaders { remotes },
            Depth::State => {
                return Err(ProtoError::Unsupported(
                    "the state of some messages alone: ask for the mailbox's".to_owned(),
                )
                .into());
            }
        };
        let ProtoOutcome::Fetched {
            items,
            flags,
            flag_colors,
            label_names,
        } = self.run(op, None, cancel).await?
        else {
            return Err(unasked("a fetch"));
        };
        // The headers came with the state, so the whole message is fetched for its bytes alone.
        let flags = if whole { Vec::new() } else { flags };
        let mut seen: HashMap<RemoteRef, Seen> = said(flags, flag_colors, label_names, Vec::new())
            .into_iter()
            .map(|seen| (seen.remote.clone(), seen))
            .collect();
        let mut came: Vec<Message> = items
            .into_iter()
            .map(|(remote, raw)| Message {
                seen: seen.remove(&remote),
                bytes: match whole {
                    true => Bytes::Whole(raw),
                    false => Bytes::Headers(raw),
                },
                remote,
                size: None,
            })
            .collect();
        // Said of one whose bytes did not come: held here already, or it will be asked for again.
        came.extend(seen.into_values().map(|seen| Message {
            remote: seen.remote.clone(),
            bytes: Bytes::None,
            seen: Some(seen),
            size: None,
        }));
        Ok(came)
    }
}

/// An answer to another question than the one asked.
fn unasked(what: &str) -> Error {
    ProtoError::Malformed(format!("{what} was answered with something else")).into()
}

/// What the server said of each message, put together.
fn said(
    flags: Vec<(RemoteRef, ReadState, Star)>,
    hues: Vec<(RemoteRef, Hue)>,
    labels: Vec<(RemoteRef, Vec<String>)>,
    threads: Vec<(RemoteRef, String)>,
) -> Vec<Seen> {
    let mut hues: HashMap<RemoteRef, Hue> = hues.into_iter().collect();
    let mut labels: HashMap<RemoteRef, Vec<String>> = labels.into_iter().collect();
    let mut threads: HashMap<RemoteRef, String> = threads.into_iter().collect();
    flags
        .into_iter()
        .map(|(remote, read, star)| Seen {
            hue: hues.remove(&remote),
            labels: labels.remove(&remote),
            thread: threads.remove(&remote),
            role: None,
            remote,
            read,
            star,
        })
        .collect()
}

/// `ingest` as a page of its own, naming `named`.
fn page(ingest: Ingest, named: Vec<Named>) -> Result<Page, Error> {
    let cursor = ingest
        .cursor
        .ok_or_else(|| ProtoError::Malformed("a mailbox with no state".to_owned()))?;
    let seen = said(
        ingest.flags,
        ingest.flag_colors,
        ingest.label_names,
        ingest.provider_threads,
    );
    Ok(Page {
        seen,
        named,
        ..Page::only(Next::End {
            cursor,
            holds: None,
        })
    })
}

/// The change number `cursor` stands at, where the server gave one. Zero is one that says
/// nothing.
fn modseq(cursor: Option<&SyncCursor>) -> Option<u64> {
    match cursor {
        Some(SyncCursor::Imap { modseq, .. }) => modseq.filter(|at| *at > 0),
        _ => None,
    }
}

impl<B: Backend + Send> Pull for Imap<B> {
    fn folders<'a>(
        &'a self,
        _: Option<&'a str>,
        cancel: &'a CancellationToken,
        _: Timestamp,
    ) -> Answer<'a, Result<Option<Listing>, Error>> {
        Box::pin(async move {
            let ProtoOutcome::Folders { caps, listed } =
                self.run(ProtoOp::ListFolders, None, cancel).await?
            else {
                return Err(unasked("a listing of folders"));
            };
            // Every account has an inbox (RFC 9051 §5.1), so a list without one is a list that
            // went wrong: kept, it would be an account with no folders and nothing said of it.
            if !listed
                .iter()
                .any(|folder| folder.special == Some(SpecialUse::Inbox))
            {
                return Err(Error::NoInbox);
            }
            Ok(Some(Listing {
                folders: Some(listed),
                caps: *caps,
                send_limit: SizeLimit::Absent,
                version: None,
            }))
        })
    }

    /// The whole of `mailbox`, or what arrived after a cursor, on one page.
    fn page<'a>(
        &'a self,
        mailbox: &'a str,
        start: Start<'a>,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Page, Error>> {
        Box::pin(async move {
            let (since, from) = match start {
                Start::Beginning => (FetchSince::Beginning, None),
                Start::Since(cursor) => (
                    FetchSince::After {
                        cursor: cursor.clone(),
                    },
                    Some(cursor),
                ),
                Start::Onward(_) => return Err(unasked("a listing of one page")),
            };
            let op = ProtoOp::FetchEnvelopes {
                mailbox: self.mailbox(mailbox),
                since,
            };
            let ingest = self.state(op, cancel).await?;
            // Numbered afresh, a UID to go on from means nothing in the mailbox.
            if let (Some(from), Some(fresh)) = (from, &ingest.cursor)
                && UidValidity::between(Some(from), fresh) == UidValidity::Reset
            {
                return Ok(Page::only(Next::Expired));
            }
            // UIDs count up as mail arrives.
            let listed = self.surveyed().await.into_iter().rev();
            let named = listed.map(|(remote, size)| Named {
                remote,
                size: Some(size),
            });
            page(ingest, named.collect())
        })
    }

    fn fetch<'a>(
        &'a self,
        wanted: &'a [RemoteRef],
        depth: Depth,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Got<Message>> {
        Box::pin(async move {
            let mut got = Vec::new();
            for wanted in by_mailbox(wanted.to_vec()) {
                match self.fetched(wanted, depth, cancel).await {
                    Ok(came) => got.extend(came),
                    Err(e) => return Got { got, end: Err(e) },
                }
            }
            Got { got, end: Ok(()) }
        })
    }
}

impl<B: Backend + Send> Recheck for Imap<B> {
    /// Without a change number to go by, every message's: a server with no `CONDSTORE` answers
    /// `CHANGEDSINCE` with an error.
    fn states<'a>(
        &'a self,
        mailbox: &'a str,
        since: Option<&'a SyncCursor>,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Page, Error>> {
        Box::pin(async move {
            let condstore = self.believed().await.condstore;
            let op = ProtoOp::FetchFlags {
                mailbox: self.mailbox(mailbox),
                since_modseq: modseq(since).filter(|_| condstore.changedsince()),
            };
            page(self.state(op, cancel).await?, Vec::new())
        })
    }

    /// Where the server has `QRESYNC` it says what went and what changed; where it has not, it
    /// lists what is left. An empty list is an emptied mailbox, and an answer.
    fn gone<'a>(
        &'a self,
        mailbox: &'a str,
        held: &'a [RemoteRef],
        since: Option<&'a SyncCursor>,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Gone, Error>> {
        Box::pin(async move {
            let quick = self.believed().await.condstore == Condstore::Qresync;
            let since = match (since, modseq(since)) {
                (Some(SyncCursor::Imap { uidvalidity, .. }), Some(modseq)) if quick => {
                    Some(Resync {
                        uidvalidity: *uidvalidity,
                        modseq,
                    })
                }
                _ => None,
            };
            let op = ProtoOp::ListRemote {
                mailbox: self.mailbox(mailbox),
                since,
            };
            let (ingest, gone) = match self.run(op, None, cancel).await? {
                // The ranges are as wide as the server cared to make them: only a UID held here
                // can be gone.
                ProtoOutcome::Resynced { ingest, vanished } => {
                    let went = |remote: &&RemoteRef| {
                        matches!((*remote, since), (
                            RemoteRef::Imap { uidvalidity, uid, .. },
                            Some(since),
                        ) if *uidvalidity == since.uidvalidity
                            && vanished.iter().any(|&(lo, hi)| (lo..=hi).contains(uid)))
                    };
                    (ingest, held.iter().filter(went).cloned().collect())
                }
                ProtoOutcome::Ingested(ingest) => {
                    let left: HashSet<RemoteRef> = self
                        .surveyed()
                        .await
                        .into_iter()
                        .map(|(remote, _)| remote)
                        .collect();
                    let went = |remote: &&RemoteRef| !left.contains(*remote);
                    (ingest, held.iter().filter(went).cloned().collect())
                }
                _ => return Err(unasked("a listing of what is left")),
            };
            Ok(Gone {
                gone,
                cursor: ingest.cursor,
                seen: said(
                    ingest.flags,
                    ingest.flag_colors,
                    ingest.label_names,
                    ingest.provider_threads,
                ),
            })
        })
    }
}

impl<B: Backend + Send> Parts for Imap<B> {
    fn trees<'a>(
        &'a self,
        remotes: &'a [RemoteRef],
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Vec<(RemoteRef, PartTree)>, Error>> {
        Box::pin(async move {
            let op = ProtoOp::FetchStructure {
                remotes: remotes.to_vec(),
            };
            match self.run(op, None, cancel).await? {
                ProtoOutcome::Structures(trees) => Ok(trees),
                _ => Err(unasked("a structure")),
            }
        })
    }

    fn sections<'a>(
        &'a self,
        remote: &'a RemoteRef,
        sections: Vec<Section>,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<HashMap<String, Vec<u8>>, Error>> {
        Box::pin(async move {
            let op = ProtoOp::FetchSections {
                remote: remote.clone(),
                sections,
            };
            match self.run(op, None, cancel).await? {
                ProtoOutcome::Sections { parts, .. } => Ok(parts.into_iter().collect()),
                _ => Err(unasked("a part")),
            }
        })
    }
}
