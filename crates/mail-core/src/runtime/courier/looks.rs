//! Keeping a folder in step with a server that is asked apart what is new, what changed and what
//! went, each on a clock of its own: the first often, the last seldom.

use super::Courier;
use super::decide::{
    MailboxState, all_held, due, header_batch, headers_wanted, held_mark, may_have_found_nothing,
    resume_point,
};
use crate::runtime::assemble::{Arrival, Destination, absorb_rebuilt_into};
use crate::runtime::pass::keep_server_sizes;
use crate::runtime::wanted::{BANDS, UNREADABLE_RETRY, backlog, header_slice};
use crate::runtime::{RuntimeError, SyncReport};
use crate::write::Came;
use jiff::Timestamp;
use mail_backends::{Depth, Error, Gone, Got, Next, Page, Parts, Pull, Recheck, Start};
use mail_domain::{
    BlobHash, MessageId, PartTree, RemoteRef, Retry, Retryable, Section, SyncCursor, UidValidity,
};
use mail_net::NetError;
use mail_proto::ProtoError;
use mail_store::{StoreError, message, remote, sync};
use std::collections::HashSet;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Above this, a message is fetched as its text, and its attachments wait on the server.
///
/// The second band's edge. Below it the whole message is a single round trip, and asking for its
/// structure costs more than it saves. Above it, one attachment is most of the bytes, and the
/// structure is a few hundred.
const PARTED_ABOVE: u64 = BANDS[1];

/// Which leaves of a large message to download with it.
///
/// Every part that could be the body — text, not declared an attachment — whatever its size,
/// because the reader needs it and a stand-in could be taken for it. And anything small enough
/// for the first band, which is mostly inline images: fetching one later costs a round trip to
/// save a few kilobytes.
fn keep_now(node: &PartTree) -> bool {
    match node {
        PartTree::Leaf {
            mime,
            octets,
            attachment,
            ..
        } => (!attachment && mime.type_() == mime::TEXT) || *octets <= BANDS[0],
        PartTree::Multipart { .. } => true,
    }
}

/// How much of what a pass left on the server one pass fetches for an account kept offline.
///
/// Two bounds, because either alone lets a pass run long: a count, for a folder of many
/// middling attachments, and bytes, for a few enormous ones. The first part is always taken
/// whatever its size, or a part larger than the byte bound would never be fetched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartBudget {
    pub parts: u32,
    pub bytes: u64,
}

impl PartBudget {
    /// The prefix of `wanted`, in its order, that fits.
    pub fn take(self, wanted: Vec<message::RemotePart>) -> Vec<message::RemotePart> {
        let mut spent: u64 = 0;
        let mut out = Vec::new();
        for part in wanted.into_iter().take(self.parts as usize) {
            if !out.is_empty() && spent.saturating_add(part.size) > self.bytes {
                break;
            }
            spent = spent.saturating_add(part.size);
            out.push(part);
        }
        out
    }
}

/// Which look at a folder has just been made.
#[derive(Clone, Copy)]
enum Sweep {
    Flags,
    Expunges,
}

/// Whether the folder was numbered afresh between `since` and `now`. A sweep that finds it so
/// says nothing of the addresses held: every one would read as gone, and its message be removed
/// with what is kept only here. The next survey drops the addresses and matches the messages
/// again by their keys.
fn renumbered(since: Option<&SyncCursor>, now: &SyncCursor) -> bool {
    UidValidity::between(since, now) == UidValidity::Reset
}

/// Where `page` ends.
fn end(page: &Page) -> Result<SyncCursor, RuntimeError> {
    match &page.next {
        Next::End { cursor, .. } => Ok(cursor.clone()),
        _ => Err(NetError::Unsupported("a listing that does not end".to_owned()).into()),
    }
}

impl Courier {
    /// List what is new, or everything where that is due, and keep the headers of what is not
    /// held, at most `budget`. Whether all that was listed is held now.
    ///
    /// Everything is listed `every` so often, and on a first look, one the last left unfinished
    /// or a folder the server has numbered afresh. What the server refuses part way is put in
    /// `report`: what came before it is kept, and the next pass asks for the rest.
    pub async fn survey(
        &mut self,
        pull: &dyn Pull,
        every: Duration,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<bool, RuntimeError> {
        let state = self.state().await?;
        let mut from = resume_point(&state, every, now);
        let start = from.as_ref().map_or(Start::Beginning, Start::Since);
        let mut page = pull.page(&self.mailbox.path, start, cancel).await?;
        if from.is_some() && matches!(page.next, Next::Expired) {
            // Every address held is of a different message: only a whole listing says what is
            // there.
            from = None;
            page = pull
                .page(&self.mailbox.path, Start::Beginning, cancel)
                .await?;
        }
        let cursor = end(&page)?;
        let listed: Vec<(RemoteRef, u64)> = page
            .named
            .into_iter()
            .map(|named| (named.remote, named.size.unwrap_or(u64::MAX))) // unknown goes last
            .collect();
        self.sizes = listed.iter().cloned().collect();

        let resumed = from.is_some();
        let nothing = may_have_found_nothing(resumed, &cursor, state.cursor.as_ref())
            && all_held(&listed, &self.held().await?);
        if !nothing {
            let validity = UidValidity::between(state.cursor.as_ref(), &cursor);
            self.write_as(validity, page.seen, Vec::new(), Some(cursor), now)
                .await?;
        }

        // From the server's listing and not the store: on a first look the store knows of nothing
        // missing. Less what is mapped already: every header again on every pass was thousands of
        // fetches for mail on disk. And less what could not be read when it was last asked for,
        // which would fail the same way.
        let held = self.held().await?;
        let mut read = self.store.read().await?;
        let resting =
            remote::unreadable::since(&mut read, &self.mailbox, now - UNREADABLE_RETRY).await?;
        drop(read);
        let mut wanted = headers_wanted(listed, &held, &resting.into_iter().collect());
        let before = report.headers_fetched;
        for band in BANDS {
            // In slices, each kept before the next is asked for, so the list grows as the pass
            // goes. The cursor never moves here, so one that stops leaves the rest wanted.
            loop {
                let fetched = report.headers_fetched - before;
                let left = budget.saturating_sub(fetched);
                let batch = header_batch(&wanted, band, header_slice(fetched, left));
                if batch.is_empty() {
                    break;
                }
                if cancel.is_cancelled() {
                    return Ok(false);
                }
                let depth = Depth::Headers { or_whole: false };
                let Got { got, end } = pull.fetch(&batch, depth, cancel).await;
                match self.absorb(got, Came::Arrived, now, report).await {
                    Ok(()) => {}
                    // Stored in part, and the report says so.
                    Err(RuntimeError::Ingest(_)) => return Ok(false),
                    Err(e) => return Err(e),
                }
                match end {
                    Ok(()) => {}
                    Err(Error::Cancelled) => return Ok(false),
                    Err(e) => {
                        report.needs_attention.push(e.to_string());
                        return Ok(false);
                    }
                }
                let sizes = batch
                    .iter()
                    .filter_map(|remote| Some((remote.clone(), *self.sizes.get(remote)?)))
                    .collect();
                keep_server_sizes(&self.store, &self.account, sizes).await?;
                wanted.retain(|(remote, _)| !batch.contains(remote));
            }
        }
        if wanted.is_empty() {
            self.mark_held().await?;
        }
        Ok(wanted.is_empty())
    }

    /// What the store holds of the folder that a look at it is decided over.
    async fn state(&self) -> Result<MailboxState, StoreError> {
        let mut read = self.store.read().await?;
        Ok(MailboxState {
            held_through: sync::held_through(&mut read, &self.mailbox).await?,
            cursor: sync::cursor(&mut read, &self.mailbox).await?,
            expunges_swept: sync::swept(&mut read, &self.mailbox).await?.expunges,
        })
    }

    async fn held(&self) -> Result<HashSet<RemoteRef>, StoreError> {
        let mut read = self.store.read().await?;
        let held = remote::held_in(&mut read, &self.mailbox).await?;
        Ok(held.into_iter().collect())
    }

    /// Everything the last listing named is held now: the next need only ask for what comes after
    /// it.
    async fn mark_held(&self) -> Result<(), StoreError> {
        let mut write = self.store.write().await?;
        // The cursor here is the one the listing just wrote, or the one it left alone.
        let cursor = sync::cursor(&mut write, &self.mailbox).await?;
        let held = sync::held_through(&mut write, &self.mailbox).await?;
        if let Some(through) = held_mark(&cursor, &held) {
            sync::mark_held_through(&mut write, &self.mailbox, &through).await?;
        }
        write.commit().await?;
        Ok(())
    }

    /// Ask what changed and what went, whichever of the two is due, `flags` and `expunges` being
    /// how often each is.
    ///
    /// Apart from what is new, because both are due when nothing arrives: an idle account is
    /// the one whose mail is being read on another device.
    pub async fn sweep(
        &self,
        server: &dyn Recheck,
        (flags, expunges): (Duration, Duration),
        cancel: &CancellationToken,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        let path = &self.mailbox.path;
        // From the store: an engine lives for one pass.
        let mut read = self.store.read().await?;
        let swept = sync::swept(&mut read, &self.mailbox).await?;
        drop(read);

        if due(swept.flags, flags, now) {
            let since = self.cursor().await?;
            match server.states(path, since.as_ref(), cancel).await {
                Ok(page) => {
                    let cursor = end(&page)?;
                    if renumbered(since.as_ref(), &cursor) {
                        return Ok(());
                    }
                    self.write(page.seen, Vec::new(), Some(cursor), now).await?;
                    self.mark_swept(now, Sweep::Flags).await?;
                }
                Err(Error::Cancelled) => return Ok(()),
                Err(e) => report.needs_attention.push(e.to_string()),
            }
        }

        if due(swept.expunges, expunges, now) {
            let since = self.cursor().await?;
            let mut read = self.store.read().await?;
            let known = remote::known_in(&mut read, &self.mailbox).await?;
            drop(read);
            match server.gone(path, &known, since.as_ref(), cancel).await {
                Ok(Gone {
                    cursor: Some(cursor),
                    ..
                }) if renumbered(since.as_ref(), &cursor) => {}
                Ok(Gone { gone, seen, cursor }) => {
                    self.write(seen, gone, cursor, now).await?;
                    self.mark_swept(now, Sweep::Expunges).await?;
                }
                Err(Error::Cancelled) => {}
                Err(e) => report.needs_attention.push(e.to_string()),
            }
        }
        Ok(())
    }

    async fn mark_swept(&self, now: Timestamp, sweep: Sweep) -> Result<(), StoreError> {
        let mut write = self.store.write().await?;
        match sweep {
            Sweep::Flags => sync::mark_flags_swept(&mut write, &self.mailbox, now).await?,
            Sweep::Expunges => sync::mark_expunges_swept(&mut write, &self.mailbox, now).await?,
        }
        write.commit().await?;
        Ok(())
    }

    /// [`Courier::bodies`], a large message as its text and structure and its attachments left on
    /// the server.
    ///
    /// All the window is showing before the rest: within one group a large message comes ahead of
    /// the small ones, and a large one from the backlog must not keep a small one the window waits
    /// on waiting.
    pub async fn bodies_in_parts<S: Pull + Parts>(
        &self,
        server: &S,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        let mut read = self.store.read().await?;
        let limit = budget as u32;
        let (mut shown, first) = backlog(
            &self.wanted,
            &mut read,
            &self.mailbox,
            &self.sizes,
            self.since,
            now,
            limit,
        )
        .await?;
        drop(read);
        let rest = shown.split_off(first);
        for group in [shown, rest] {
            // A size of `u64::MAX` is unknown and not enormous: fetched whole.
            let (parted, whole): (Vec<_>, Vec<_>) = group
                .into_iter()
                .partition(|(_, size)| *size != u64::MAX && *size > PARTED_ABOVE);
            let parted = parted.into_iter().map(|(remote, _)| remote).collect();
            let mut batch: Vec<RemoteRef> = whole.into_iter().map(|(remote, _)| remote).collect();
            match self.parted(server, parted, cancel, now, report).await {
                Ok(leftover) => batch.extend(leftover),
                Err(RuntimeError::Cancelled) => return Ok(()),
                Err(e) => return Err(e),
            }
            if batch.is_empty() {
                continue;
            }
            let Got { got, end } = server.fetch(&batch, Depth::Whole, cancel).await;
            report.bodies_fetched += self.keep_bodies(got, now, report).await?;
            match end {
                Ok(()) => {}
                Err(Error::Cancelled) => return Ok(()),
                Err(e) => {
                    report.saw(&e.retry());
                    report.needs_attention.push(e.to_string());
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// Fetch the messages at `remotes` as their text and structure. Which could not be had that
    /// way, for the caller to fetch whole, which is always right and only slower: one the server
    /// cannot describe (some crash doing it), one that is not multipart and has nothing to leave
    /// behind, one a section of which did not come.
    async fn parted(
        &self,
        server: &dyn Parts,
        remotes: Vec<RemoteRef>,
        cancel: &CancellationToken,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<Vec<RemoteRef>, RuntimeError> {
        if remotes.is_empty() {
            return Ok(remotes);
        }
        let trees = match server.trees(&remotes, cancel).await {
            Ok(trees) => trees,
            Err(Error::Cancelled) => return Err(RuntimeError::Cancelled),
            Err(e) => {
                log::debug!("large messages are fetched whole, with no structure to go by: {e}");
                return Ok(remotes);
            }
        };
        let mut whole: Vec<RemoteRef> = remotes
            .into_iter()
            .filter(|r| !trees.iter().any(|(described, _)| described == r))
            .collect();
        for (remote, tree) in trees {
            let raw = match self.rebuilt(server, &remote, &tree, cancel).await {
                Ok(raw) => raw,
                Err(Error::Cancelled) => return Err(RuntimeError::Cancelled),
                Err(e) => {
                    log::debug!("a large message is fetched whole, its parts did not come: {e}");
                    None
                }
            };
            let Some(raw) = raw else {
                whole.push(remote);
                continue;
            };
            let mailbox = self.holding(&remote);
            let to = Destination {
                role: self.filed(&mailbox),
                mailbox,
                came: Came::Kept,
            };
            let arrival = vec![Arrival { remote, raw }];
            absorb_rebuilt_into(&self.store, self.account.clone(), to, arrival, now).await?;
            report.bodies_fetched += 1;
        }
        Ok(whole)
    }

    /// The message `tree` describes with its attachments left out, or `None` where it cannot be
    /// put together so.
    async fn rebuilt(
        &self,
        server: &dyn Parts,
        remote: &RemoteRef,
        tree: &PartTree,
        cancel: &CancellationToken,
    ) -> Result<Option<Vec<u8>>, Error> {
        let Some(sections) = mail_domain::mime::sections_for(tree, &keep_now) else {
            return Ok(None);
        };
        let parts = server.sections(remote, sections, cancel).await?;
        Ok(mail_domain::mime::reconstruct(tree, &parts))
    }

    /// Fetch attachments that earlier passes left on the server, for an account kept offline in
    /// full: smallest first, so the largest come last, within `budget`.
    ///
    /// A part the server will not give is named and passed over, so one bad part cannot hold the
    /// rest back pass after pass; a refused sign-in, a rate limit or a dropped connection ends
    /// the step, since every part after it would meet the same.
    pub async fn parts_left(
        &self,
        server: &dyn Parts,
        cancel: &CancellationToken,
        budget: PartBudget,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        let mut read = self.store.read().await?;
        let wanted = message::remote_parts_in(&mut read, &self.mailbox, budget.parts).await?;
        drop(read);
        for part in budget.take(wanted) {
            match self.part(server, part.message, &part.section, cancel).await {
                Ok(_) => report.parts_fetched += 1,
                Err(RuntimeError::Cancelled) => break,
                Err(e) => {
                    let retry = e.retry();
                    report.saw(&retry);
                    report.needs_attention.push(format!(
                        "{}: part {} of a message: {e}",
                        self.mailbox.path, part.section
                    ));
                    if !matches!(retry, Retry::Fatal) {
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    /// Download one attachment left on the server, and record it as held. Its headers come with
    /// it, because they say how the bytes are encoded.
    pub async fn part(
        &self,
        server: &dyn Parts,
        message: MessageId,
        section: &Section,
        cancel: &CancellationToken,
    ) -> Result<BlobHash, RuntimeError> {
        let mut read = self.store.read().await?;
        let remote = remote::addresses_of(&mut read, message)
            .await?
            .into_iter()
            .find(|remote| matches!(remote, RemoteRef::Imap { .. }))
            .ok_or_else(|| {
                ProtoError::Unsupported(
                    "fetching part of a message that has no IMAP address".to_owned(),
                )
            })?;
        drop(read);
        let header = section.mime().ok_or_else(|| {
            let name = section.as_str();
            ProtoError::Malformed(format!("{name:?} is not a part with headers of its own"))
        })?;
        let asked = vec![header.clone(), section.clone()];
        let parts = server.sections(&remote, asked, cancel).await?;
        let (Some(mime), Some(content)) = (parts.get(header.as_str()), parts.get(section.as_str()))
        else {
            return Err(ProtoError::Malformed(format!(
                "the server did not send section {section} and its headers"
            ))
            .into());
        };
        let bytes = crate::runtime::reading::decode_part(mime, content);
        let mut write = self.store.write().await?;
        let blob = mail_store::blob::put(&mut write, &bytes).await?;
        message::hold_part(&mut write, message, section, blob, bytes.len() as u64).await?;
        write.commit().await?;
        Ok(blob)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_budget_stops_at_its_count_or_its_bytes_and_always_takes_one() {
        let part = |n: u128, size: u64| message::RemotePart {
            message: MessageId::from_uuid(uuid::Uuid::from_u128(n)),
            section: "2".parse().unwrap(),
            size,
        };
        let sizes = |parts: Vec<message::RemotePart>| -> Vec<u64> {
            parts.into_iter().map(|p| p.size).collect()
        };
        let wanted = vec![part(1, 10), part(2, 20), part(3, 30), part(4, 40)];
        const CASES: &[(u32, u64, &[u64])] = &[
            (10, 1_000, &[10, 20, 30, 40]),
            (2, 1_000, &[10, 20]),
            (10, 60, &[10, 20, 30]),
            (10, 59, &[10, 20]),
            // A part larger than the whole byte bound is still fetched, alone.
            (10, 5, &[10]),
        ];
        for (parts, bytes, want) in CASES {
            let budget = PartBudget {
                parts: *parts,
                bytes: *bytes,
            };
            assert_eq!(sizes(budget.take(wanted.clone())), *want, "{budget:?}");
        }
    }
}
