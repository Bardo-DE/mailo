//! The copies of drafts on a server: putting one up, removing one, and reading what the Drafts
//! folder holds against the links kept here ([`mail_store::draft`]), so that a draft begun on
//! another device is brought in and one sent or thrown away there goes here too.
//!
//! What to do is [`mail_logic::draft_copy`]'s and how a server is asked is
//! [`mail_backends::Drafts`]'s; this does it, in the one order for every protocol. All of it is
//! done holding the account's [`turn`], so the folder is never listed while another process puts
//! a copy in it. The copy goes up before the one it replaces is removed, and a draft here is
//! thrown away only when it says what the server's copy said, so whatever is cut off leaves a
//! draft too many.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use mail_backends::{DraftFolder, Drafts, Removed};
use mail_domain::{
    AccountId, BlobHash, Change, ChangeId, Draft, DraftId, Identity, IdentityId, MailboxRef,
    Message, Original, Patch, PendingAttachment, RemoteRef, Retry, Retryable, RfcMessageId,
    SendState,
};
use mail_logic::draft_copy::{
    Arrived, CopyId, Here, Link, Listed, Numbering, Step, Wanted, Written, arrived, settle,
};
use mail_logic::draft_incoming::{self, Incoming, Refusal};
use mail_store::draft::{DraftCopy, Place, Refused, Waits};
use mail_store::{Reads, Store, Write};
use tokio_util::sync::CancellationToken;

use crate::runtime::courier::Courier;
use crate::runtime::server_drafts::{self, protected};
use crate::runtime::turn::turn;
use crate::runtime::{RuntimeError, SyncReport};

/// The most copies one pass downloads. A copy comes whole, attachments and all, and the outbox
/// waits behind the pass: the rest of a large folder comes in over the passes after.
const FETCHED_PER_PASS: usize = 20;

/// How long a pass goes on starting downloads, for the same reason on a slow line. One is always
/// made, so that every pass gets further.
const FETCHING_FOR: Duration = Duration::from_secs(60);

/// An upload under way: the link made for it before the server was asked, and what to ask.
pub(crate) struct Upload {
    pub(crate) link: CopyId,
    pub(crate) draft: DraftId,
    pub(crate) message_id: String,
    pub(crate) raw: Vec<u8>,
}

/// Link `draft` to the copy about to be put in the Drafts folder, and say what to put there. The link is written before the server is asked, with the hash of the bytes, so a copy
/// whose answer is lost is known again when the folder lists it.
///
/// `None` when nothing is to go: the draft is gone, sent or to be protected, or its copy already
/// says what it says.
pub(crate) async fn begin_upload(
    store: &Store,
    account: &AccountId,
    draft: DraftId,
) -> Result<Option<Upload>, RuntimeError> {
    let mut write = store.write().await?;
    let Some(draft) = crate::read::draft(&mut write, draft).await? else {
        return Ok(None);
    };
    if draft.account != *account || draft.state != SendState::Editing {
        return Ok(None);
    }
    if protected(&draft) {
        mail_store::draft::unwant(&mut write, draft.id, None).await?;
        write.commit().await?;
        return Ok(None);
    }
    let agreed = draft.fingerprint();
    let links = mail_store::draft::links(&mut write, account).await?;
    let kept: Vec<&(CopyId, DraftCopy)> = links
        .iter()
        .filter(|(_, link)| link.draft == draft.id && link.wanted == Wanted::Kept)
        .collect();
    if kept
        .iter()
        .any(|(_, link)| link.place.is_some() && link.agreed == agreed)
    {
        return Ok(None);
    }
    let Some(own) = server_drafts::message_id(&mut write, &draft).await? else {
        return Ok(None);
    };
    // A draft keeps the `Message-ID` its copy came with. One whose own id another draft's copy
    // carries (a draft kept beside the one that took its place) takes a new one.
    let message_id = match kept
        .last()
        .map(|(_, link)| &link.message_id)
        .filter(|id| mail_proto::backend::fits_draft_search(id))
    {
        Some(linked) => linked.clone(),
        None if links
            .iter()
            .any(|(_, link)| link.draft != draft.id && link.message_id == own) =>
        {
            match own.split_once('@') {
                Some((_, domain)) => format!("{}@{domain}", DraftId::generate()),
                None => own,
            }
        }
        None => own,
    };
    let Some(raw) = server_drafts::copy(&mut write, draft.id, &message_id).await? else {
        return Ok(None);
    };
    let put = BlobHash::of(&raw);
    // The same bytes tried again: the link made for them then stands.
    let link = match kept
        .iter()
        .find(|(_, link)| link.place.is_none() && link.put == Some(put))
    {
        Some((id, _)) => *id,
        None => {
            mail_store::draft::link(
                &mut write,
                &DraftCopy {
                    account: account.clone(),
                    draft: draft.id,
                    place: None,
                    message_id: message_id.clone(),
                    put: Some(put),
                    agreed,
                    wanted: Wanted::Kept,
                },
            )
            .await?
        }
    };
    write.commit().await?;
    Ok(Some(Upload {
        link,
        draft: draft.id,
        message_id,
        raw,
    }))
}

/// The server took the upload: place its link where it said, as `place` has it, and mark the
/// copies it replaces to be removed.
pub(crate) async fn uploaded(
    store: &Store,
    upload_link: CopyId,
    draft: DraftId,
    place: Option<(RemoteRef, Option<String>)>,
) -> Result<(), RuntimeError> {
    let mut write = store.write().await?;
    // With no address said, the next listing finds it by its bytes.
    if let Some((remote, version)) = place {
        let place = Place { remote, version };
        mail_store::draft::place(&mut write, upload_link, &place).await?;
    }
    mail_store::draft::unwant(&mut write, draft, Some(upload_link)).await?;
    write.commit().await?;
    Ok(())
}

/// The server refused the upload, or was not asked: nothing was put there, so its link says
/// nothing.
pub(crate) async fn refused_upload(store: &Store, upload: CopyId) -> Result<(), RuntimeError> {
    let mut write = store.write().await?;
    mail_store::draft::unlink(&mut write, upload).await?;
    write.commit().await?;
    Ok(())
}

/// What one reading of an account's Drafts folder works with.
struct Folder<'a> {
    server: &'a dyn Drafts,
    store: &'a Arc<Store>,
    account: &'a AccountId,
    path: &'a str,
    cancel: &'a CancellationToken,
    now: Timestamp,
}

/// List the Drafts folder at `path` and do what [`settle`] says of it, one step at a time,
/// stopping at the first that fails. A listing that does not come whole decides nothing.
pub(crate) async fn reconcile(
    server: &dyn Drafts,
    store: &Arc<Store>,
    account: &AccountId,
    path: &str,
    cancel: &CancellationToken,
    now: Timestamp,
) -> Result<(), RuntimeError> {
    // Without a turn an upload by another process could run now, and its copy would not be in the
    // listing: better to leave the folder for the next pass than to decide from that.
    let Some(_turn) = turn(store, account, cancel).await? else {
        return Ok(());
    };
    let folder = Folder {
        server,
        store,
        account,
        path,
        cancel,
        now,
    };
    let started = tokio::time::Instant::now();
    let Some(DraftFolder {
        uidvalidity,
        drafts: found,
    }) = server.list(path, cancel).await?
    else {
        return Ok(());
    };

    let mut write = store.write().await?;
    let identities = identities_hash(&mail_store::account::identities(&mut write, account).await?);
    // The copies left there, and among them those still waiting for what they lacked.
    let mut refused: HashSet<RemoteRef> = HashSet::new();
    let mut waiting: HashSet<RemoteRef> = HashSet::new();
    for Refused {
        remote,
        version,
        waits,
    } in mail_store::draft::refused(&mut write, account).await?
    {
        // Gone, or written again since it was read.
        if !found
            .iter()
            .any(|copy| copy.remote == remote && copy.version == version)
        {
            mail_store::draft::forget_refused(&mut write, account, &remote).await?;
            continue;
        }
        let waits_on = match waits {
            Waits::Nothing => true,
            Waits::Identities(then) => then == identities,
            Waits::Message(id) => named(&mut write, account, Some(&id)).await?.is_none(),
        };
        if waits_on {
            waiting.insert(remote.clone());
        }
        refused.insert(remote);
    }
    let mut links = Vec::new();
    // The `Message-ID` of each copy a link places, which is not asked for again.
    let mut placed: HashMap<RemoteRef, String> = HashMap::new();
    for (id, copy) in mail_store::draft::links(&mut write, account).await? {
        let mut numbering = Numbering::Same;
        if let Some(Place { remote, .. }) = &copy.place {
            if let RemoteRef::Imap {
                uidvalidity: then, ..
            } = remote
                && Some(*then) != uidvalidity
            {
                numbering = Numbering::New;
            }
            placed.insert(remote.clone(), copy.message_id.clone());
        }
        let here = here_of(&mut write, &copy).await?;
        links.push(as_link(id, &copy, here, numbering));
    }
    write.commit().await?;

    let unknown: Vec<RemoteRef> = found
        .iter()
        .filter(|copy| {
            copy.message_id.is_none()
                && !placed.contains_key(&copy.remote)
                && !refused.contains(&copy.remote)
        })
        .map(|copy| copy.remote.clone())
        .collect();
    if !unknown.is_empty() {
        for (remote, id) in server.describe(unknown, cancel).await? {
            placed.extend(id.map(|id| (remote, id)));
        }
    }
    let listed: Vec<Listed> = found
        .into_iter()
        .filter(|copy| !waiting.contains(&copy.remote))
        .map(|copy| Listed {
            message_id: copy
                .message_id
                .clone()
                .or_else(|| placed.get(&copy.remote).cloned()),
            ..copy
        })
        .collect();

    // Links whose fate a copy read has already settled.
    let mut settled: HashSet<CopyId> = HashSet::new();
    let mut fetched = 0;
    // Whether a copy was left for the next pass: it may be what became of a draft whose own is gone.
    let mut unread = false;
    for step in settle(&listed, &links) {
        if cancel.is_cancelled() {
            return Err(RuntimeError::Cancelled);
        }
        match step {
            // Left for the next pass, and with it the link it would replace. The copies that
            // replace a link's are first among these ([`settle`]).
            Step::Fetch { .. }
                if fetched == FETCHED_PER_PASS
                    || (fetched > 0 && started.elapsed() >= FETCHING_FOR) =>
            {
                unread = true;
            }
            Step::Fetch { copy, replaces } => {
                fetched += 1;
                let replaces = replaces.filter(|id| !settled.contains(id));
                let Some(done) = folder.bring_in(&copy, replaces, &listed).await? else {
                    return Ok(());
                };
                settled.extend(done);
            }
            Step::Upload(id) if !settled.contains(&id) => folder.put_up_again(id).await?,
            Step::Remove(id) if !settled.contains(&id) => {
                remove(server, store, account, path, id, cancel, now).await?;
            }
            Step::Throw(_) if unread => {}
            Step::Throw(id) if !settled.contains(&id) => folder.throw(id).await?,
            Step::Forget(id) if !settled.contains(&id) => folder.forget(id).await?,
            Step::Upload(_) | Step::Remove(_) | Step::Throw(_) | Step::Forget(_) => {}
        }
    }
    Ok(())
}

/// The `Message-ID` in `message`, a whole message or its headers, without angle brackets.
fn message_id_of(message: &[u8]) -> Option<String> {
    mail_domain::mime::parse(message)
        // Headers that cannot be read name no draft.
        .ok()
        .and_then(|parsed| parsed.rfc_message_id)
        .map(|id| id.as_str().to_owned())
}

/// How [`draft_incoming::read`] finds a draft's identity. Raised when it finds more, so that the
/// copies left on the server for want of one are read again.
const SENDER_RULE: &str = "2\n";

/// What tells whether an account's draft may find an identity it did not find before: the rule,
/// and the addresses the account sends from.
fn identities_hash(identities: &[Identity]) -> BlobHash {
    let mut addresses: Vec<String> = identities
        .iter()
        .map(|identity| format!("{}\n", identity.from.email))
        .collect();
    addresses.sort();
    BlobHash::of(format!("{SENDER_RULE}{}", addresses.concat()).as_bytes())
}

impl Folder<'_> {
    fn mailbox(&self) -> MailboxRef {
        MailboxRef {
            account: self.account.clone(),
            path: self.path.to_owned(),
        }
    }

    async fn forget(&self, id: CopyId) -> Result<(), RuntimeError> {
        let mut write = self.store.write().await?;
        mail_store::draft::unlink(&mut write, id).await?;
        write.commit().await?;
        Ok(())
    }

    /// The copy of link `id` is not there, and its draft has words to put up.
    async fn put_up_again(&self, id: CopyId) -> Result<(), RuntimeError> {
        let mut write = self.store.write().await?;
        let Some(link) = link_of(&mut write, self.account, id).await? else {
            return Ok(());
        };
        mail_store::draft::unlink(&mut write, id).await?;
        if let Some(draft) = crate::read::draft(&mut write, link.draft).await?
            && draft.state == SendState::Editing
            && draft.account == *self.account
        {
            server_drafts::queue_keep(&mut write, &draft, self.mailbox(), self.now).await?;
        }
        write.commit().await?;
        Ok(())
    }

    /// The copy of link `id` went from the server: so does its draft, when it still says what
    /// the copy said, no other copy of it is wanted, and none was left there that may be it.
    async fn throw(&self, id: CopyId) -> Result<(), RuntimeError> {
        let mut write = self.store.write().await?;
        let Some(link) = link_of(&mut write, self.account, id).await? else {
            return Ok(());
        };
        let doubted = mail_store::draft::doubted(&mut write, id).await?;
        mail_store::draft::unlink(&mut write, id).await?;
        let others = mail_store::draft::links_of(&mut write, link.draft)
            .await?
            .iter()
            .any(|(_, other)| other.wanted == Wanted::Kept);
        if let Some(draft) = crate::read::draft(&mut write, link.draft).await?
            && !others
            && !doubted
            && draft.state == SendState::Editing
            && draft.fingerprint() == link.agreed
        {
            delete(&mut write, &draft, self.now).await?;
        }
        write.commit().await?;
        Ok(())
    }

    /// Read the copy `copy`, which no link places, and keep what it says. `replaces` is the link
    /// whose copy it took the place of. The links settled by it, or `None` when it could not be
    /// read from the server, and nothing after it is to be done.
    async fn bring_in(
        &self,
        copy: &Listed,
        replaces: Option<CopyId>,
        listed: &[Listed],
    ) -> Result<Option<Vec<CopyId>>, RuntimeError> {
        let Some(raw) = self.server.read(&copy.remote, self.cancel).await? else {
            return Ok(None);
        };
        let hash = BlobHash::of(&raw);
        let place = Place {
            remote: copy.remote.clone(),
            version: copy.version.clone(),
        };
        let mut write = self.store.write().await?;
        let links = mail_store::draft::links(&mut write, self.account).await?;
        let is_listed = |link: &DraftCopy| {
            link.place
                .as_ref()
                .is_some_and(|at| listed.iter().any(|copy| copy.remote == at.remote))
        };

        // Our own bytes, come back.
        let ours = || links.iter().filter(|(_, link)| link.put == Some(hash));
        let mine = ours()
            .find(|(_, link)| link.place.is_none())
            .or_else(|| ours().find(|(_, link)| !is_listed(link)))
            .or_else(|| ours().next());
        if let Some((id, link)) = mine {
            let mut settled = vec![*id];
            if is_listed(link) {
                // There twice: this one is surplus.
                let surplus = DraftCopy {
                    place: Some(place),
                    wanted: Wanted::Removed,
                    ..link.clone()
                };
                mail_store::draft::link(&mut write, &surplus).await?;
            } else {
                let here = here_of(&mut write, link).await?;
                mail_store::draft::place(&mut write, *id, &place).await?;
                let own = as_link(*id, link, here, Numbering::Same);
                if arrived(Written::Here, Some(&own)) == Arrived::Linked {
                    // The uploads before this one are replaced by it; a later one stands.
                    for (other, older) in &links {
                        if older.draft == link.draft && other < id && older.wanted == Wanted::Kept {
                            mail_store::draft::unwant_one(&mut write, *other).await?;
                        }
                    }
                }
            }
            if let Some(old) = replaces.filter(|old| old != id) {
                mail_store::draft::unlink(&mut write, old).await?;
                settled.push(old);
            }
            write.commit().await?;
            return Ok(Some(settled));
        }

        let settled: Vec<CopyId> = replaces.into_iter().collect();
        let replaced = replaces.and_then(|old| links.iter().find(|(id, _)| *id == old));
        let held = match replaced {
            Some((_, link)) => crate::read::draft(&mut write, link.draft).await?,
            None => None,
        };
        let was = held.map(|draft| draft.identity);
        let incoming = match read(&mut write, self.account, &raw, was, self.now).await? {
            Ok(incoming) => incoming,
            Err((why, waits)) => {
                log::info!("a draft on the server is left there: {why}");
                let version = copy.version.as_deref();
                mail_store::draft::refuse(&mut write, self.account, &copy.remote, version, &waits)
                    .await?;
                if let Some(old) = replaces {
                    mail_store::draft::unlink(&mut write, old).await?;
                }
                // Where it took the place of a wanted copy, whose draft it is is known.
                if replaced.is_none_or(|(_, link)| link.wanted == Wanted::Removed) {
                    mail_store::draft::doubt(&mut write, self.account).await?;
                }
                write.commit().await?;
                return Ok(Some(settled));
            }
        };
        mail_store::draft::forget_refused(&mut write, self.account, &copy.remote).await?;
        let mut draft = incoming.draft;
        for file in incoming.files {
            let blob = mail_store::blob::put(&mut write, &file.bytes).await?;
            draft.attachments.push(PendingAttachment {
                name: file.name,
                mime: file.mime,
                blob,
                cid: file.cid,
            });
        }
        if let Some(passed) = incoming.original {
            let mut pictures = Vec::with_capacity(passed.pictures.len());
            for file in passed.pictures {
                let blob = mail_store::blob::put(&mut write, &file.bytes).await?;
                pictures.push(PendingAttachment {
                    name: file.name,
                    mime: file.mime,
                    blob,
                    cid: file.cid,
                });
            }
            draft.original = Some(Original {
                text: passed.text,
                html: mail_store::blob::put(&mut write, passed.html.as_bytes()).await?,
                pictures,
            });
        }
        let said = draft.fingerprint();
        // A message with no id carries none for a later copy to be matched by.
        let message_id = message_id_of(&raw).unwrap_or_default();
        let linked = |draft: DraftId, agreed: BlobHash, wanted: Wanted| DraftCopy {
            account: self.account.clone(),
            draft,
            place: Some(place.clone()),
            message_id: message_id.clone(),
            put: None,
            agreed,
            wanted,
        };

        // An upload whose answer was lost, by a server that did not keep what names it: known by
        // what it says. Its `Message-ID` and bytes may both be the server's own by now.
        let lost = links.iter().find(|(_, link)| {
            replaces.is_none()
                && link.place.is_none()
                && link.wanted == Wanted::Kept
                && link.agreed == said
        });
        if let Some((id, link)) = lost {
            mail_store::draft::place(&mut write, *id, &place).await?;
            for (other, older) in &links {
                if older.draft == link.draft && other < id && older.wanted == Wanted::Kept {
                    mail_store::draft::unwant_one(&mut write, *other).await?;
                }
            }
            write.commit().await?;
            return Ok(Some(vec![*id]));
        }

        if let Some((old, link)) = replaced {
            let now_says = crate::read::draft(&mut write, link.draft)
                .await?
                .filter(|local| local.account == *self.account && local.state == SendState::Editing)
                .map(|local| local.fingerprint());
            // The words the copy had, in another place, or the words the draft has now: the same
            // copy of the same draft, not another. A discarded one stays discarded.
            let both = link.wanted == Wanted::Kept && now_says == Some(said);
            if said == link.agreed || both {
                let link = linked(link.draft, said, link.wanted);
                mail_store::draft::relink(&mut write, *old, &link).await?;
                write.commit().await?;
                return Ok(Some(settled));
            }
        } else if let Some((local, agreed, wanted)) = self
            .put_up_unlinked(&mut write, &message_id, &draft)
            .await?
        {
            mail_store::draft::link(&mut write, &linked(local, agreed, wanted)).await?;
            write.commit().await?;
            return Ok(Some(settled));
        }

        let replaced = match replaced {
            Some((id, link)) => {
                let here = here_of(&mut write, link).await?;
                Some((as_link(*id, link, here, Numbering::Same), link))
            }
            None => None,
        };
        let new = draft.id;
        crate::write::apply(
            &mut write,
            self.account,
            &Patch {
                id: ChangeId::generate(),
                changes: vec![Change::DraftUpsert(Box::new(draft))],
            },
            self.now,
        )
        .await?;
        // What the two agree on is the draft as it reads back.
        let agreed = crate::read::draft(&mut write, new)
            .await?
            .map_or(said, |stored| stored.fingerprint());
        mail_store::draft::link(&mut write, &linked(new, agreed, Wanted::Kept)).await?;
        if let Some((link, stored)) = replaced {
            mail_store::draft::unlink(&mut write, link.id).await?;
            let becomes = arrived(Written::Elsewhere, Some(&link));
            if matches!(becomes, Arrived::InPlace | Arrived::Beside)
                && let Some(old) = crate::read::draft(&mut write, link.draft).await?
                && old.state == SendState::Editing
            {
                if becomes == Arrived::InPlace && old.fingerprint() == stored.agreed {
                    delete(&mut write, &old, self.now).await?;
                    mail_store::draft::replaced(&mut write, old.id, new).await?;
                } else {
                    server_drafts::queue_keep(&mut write, &old, self.mailbox(), self.now).await?;
                }
            }
        }
        write.commit().await?;
        Ok(Some(settled))
    }

    /// The draft here, linked to no copy, whose copy this is: one put up before links were kept,
    /// which carries its `Message-ID`, `message_id`, and says what `incoming` says. With the
    /// link it is to have: a protected draft's copy is to be removed.
    async fn put_up_unlinked(
        &self,
        write: &mut Write,
        message_id: &str,
        incoming: &Draft,
    ) -> Result<Option<(DraftId, BlobHash, Wanted)>, RuntimeError> {
        for local in crate::read::drafts(write, self.account).await? {
            if local.state != SendState::Editing
                || server_drafts::message_id(write, &local).await?.as_deref() != Some(message_id)
                || !mail_store::draft::links_of(write, local.id)
                    .await?
                    .is_empty()
            {
                continue;
            }
            let plain = Draft {
                openpgp: None,
                smime: None,
                ..local.clone()
            };
            if plain.fingerprint() != incoming.fingerprint() {
                return Ok(None);
            }
            let wanted = if protected(&local) {
                Wanted::Removed
            } else {
                Wanted::Kept
            };
            return Ok(Some((local.id, local.fingerprint(), wanted)));
        }
        Ok(None)
    }
}

/// `raw` as a draft of `account`, with the messages it answers and forwards looked up here. `was`
/// is the identity of the draft it is a newer writing of.
async fn read(
    write: &mut Write,
    account: &AccountId,
    raw: &[u8],
    was: Option<IdentityId>,
    now: Timestamp,
) -> Result<Result<Incoming, (Refusal, Waits)>, RuntimeError> {
    let identities = mail_store::account::identities(write, account).await?;
    let mut incoming = match draft_incoming::read(raw, &identities, was, now, BlobHash::of) {
        Ok(incoming) => incoming,
        Err(why) => {
            let waits = match why {
                Refusal::NoIdentity => Waits::Identities(identities_hash(&identities)),
                _ => Waits::Nothing,
            };
            return Ok(Err((why, waits)));
        }
    };
    incoming.reorder(BlobHash::of);
    let parent = named(write, account, incoming.in_reply_to.as_ref()).await?;
    let forwarded = named(write, account, incoming.forward_of.as_ref()).await?;
    // A thread it names no answered message of is not one that can come.
    let waits = incoming
        .in_reply_to
        .clone()
        .map_or(Waits::Nothing, Waits::Message);
    Ok(incoming
        .answering(parent.as_ref())
        .map(|incoming| incoming.forwarding(forwarded.as_ref()))
        .map_err(|why| (why, waits)))
}

/// The message of `account` whose `Message-ID` is `id`, when it is here.
async fn named(
    reads: &mut impl Reads,
    account: &AccountId,
    id: Option<&RfcMessageId>,
) -> Result<Option<Message>, RuntimeError> {
    let Some(id) = id else {
        return Ok(None);
    };
    match mail_store::message::by_rfc_id(reads, account, id).await? {
        Some(held) => Ok(crate::read::message(reads, held).await?),
        None => Ok(None),
    }
}

async fn delete(write: &mut Write, draft: &Draft, now: Timestamp) -> Result<(), RuntimeError> {
    crate::write::apply(
        write,
        &draft.account,
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::DraftDelete(draft.id)],
        },
        now,
    )
    .await?;
    Ok(())
}

async fn link_of(
    reads: &mut impl Reads,
    account: &AccountId,
    id: CopyId,
) -> Result<Option<DraftCopy>, RuntimeError> {
    Ok(mail_store::draft::links(reads, account)
        .await?
        .into_iter()
        .find_map(|(at, link)| (at == id).then_some(link)))
}

/// The draft of `link`, beside what it said when it and its copy last agreed.
async fn here_of(reads: &mut impl Reads, link: &DraftCopy) -> Result<Here, RuntimeError> {
    let draft = crate::read::draft(reads, link.draft)
        .await?
        .filter(|draft| draft.account == link.account);
    Ok(match draft {
        None => Here::Absent,
        Some(draft) if draft.state != SendState::Editing => Here::Leaving,
        Some(draft) if draft.fingerprint() == link.agreed => Here::AsAgreed,
        Some(_) => Here::Changed,
    })
}

fn as_link(id: CopyId, copy: &DraftCopy, here: Here, numbering: Numbering) -> Link {
    Link {
        id,
        draft: copy.draft,
        remote: copy.place.as_ref().map(|place| place.remote.clone()),
        version: copy.place.as_ref().and_then(|place| place.version.clone()),
        message_id: copy.message_id.clone(),
        wanted: copy.wanted,
        here,
        numbering,
    }
}

/// Remove from the server each copy marked to go and placed. Why one could not be; it stays
/// linked, and is tried again.
async fn remove_unwanted(
    server: &dyn Drafts,
    store: &Arc<Store>,
    account: &AccountId,
    path: &str,
    cancel: &CancellationToken,
    now: Timestamp,
) -> Result<Option<RuntimeError>, RuntimeError> {
    let going: Vec<CopyId> = {
        let mut read = store.read().await?;
        mail_store::draft::links(&mut read, account)
            .await?
            .into_iter()
            .filter(|(_, link)| link.wanted == Wanted::Removed && link.place.is_some())
            .map(|(id, _)| id)
            .collect()
    };
    if going.is_empty() {
        return Ok(None);
    }
    let Some(_turn) = turn(store, account, cancel).await? else {
        return Ok(None);
    };
    for id in going {
        if let Err(why) = remove(server, store, account, path, id, cancel, now).await {
            // The next is likely to fail the same way.
            return Ok(Some(why));
        }
    }
    Ok(None)
}

/// Remove the copy of link `id` from the server, at the address the link holds, and the link.
///
/// Not one that is the only copy of a draft still being written here, which a discard taken back
/// leaves: another is put up first, and this goes after it.
async fn remove(
    server: &dyn Drafts,
    store: &Arc<Store>,
    account: &AccountId,
    path: &str,
    id: CopyId,
    cancel: &CancellationToken,
    now: Timestamp,
) -> Result<(), RuntimeError> {
    let mut write = store.write().await?;
    let Some(link) = link_of(&mut write, account, id).await? else {
        return Ok(());
    };
    let (Wanted::Removed, Some(place)) = (link.wanted, &link.place) else {
        return Ok(());
    };
    let replaced = mail_store::draft::links_of(&mut write, link.draft)
        .await?
        .iter()
        .any(|(_, other)| other.wanted == Wanted::Kept);
    if let Some(draft) = crate::read::draft(&mut write, link.draft).await?
        && !replaced
        && draft.account == *account
        && draft.state == SendState::Editing
        && !protected(&draft)
    {
        let mailbox = MailboxRef {
            account: account.clone(),
            path: path.to_owned(),
        };
        server_drafts::queue_keep(&mut write, &draft, mailbox, now).await?;
        write.commit().await?;
        return Ok(());
    }
    drop(write);
    let written = match link.put {
        Some(_) => Written::Here,
        None => Written::Elsewhere,
    };
    let version = place.version.as_deref();
    let removed = server
        .remove(&place.remote, version, written, cancel)
        .await?;
    match removed {
        Removed::Gone => {
            let mut write = store.write().await?;
            mail_store::draft::unlink(&mut write, id).await?;
            write.commit().await?;
        }
        // The next listing says what became of it.
        Removed::Stays => {}
    }
    Ok(())
}

impl Courier {
    /// The Drafts folder this account keeps copies of drafts in on its server.
    pub fn drafts_folder(&self) -> Option<String> {
        server_drafts::folder(&self.plan.incoming, self.caps.as_ref()?)
    }

    /// Bring this account's drafts and the copies of them on its server into step
    /// ([`reconcile`]), where it keeps them.
    pub async fn sync_drafts(
        &self,
        server: &dyn Drafts,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        let Some(path) = self.drafts_folder() else {
            return Ok(());
        };
        reconcile(server, &self.store, &self.account, &path, cancel, now).await
    }

    /// Remove the draft copies a drain, or a discard, left to go, and say in `report` what could
    /// not be. Not after a refused sign-in or a rate limit, which would only add one more.
    pub async fn remove_dropped_drafts(
        &self,
        server: &dyn Drafts,
        cancel: &CancellationToken,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        if !report.verdict.retries().is_empty() {
            return Ok(());
        }
        let Some(path) = self.drafts_folder() else {
            return Ok(());
        };
        let why = remove_unwanted(server, &self.store, &self.account, &path, cancel, now).await?;
        if let Some(why) = why {
            // One that will be tried again is no trouble of the person's.
            match why.retry() {
                Retry::Fatal => report.needs_attention.push(format!(
                    "an old draft may still be in Drafts on the server: {why}"
                )),
                retry => {
                    log::warn!("an old draft is still in Drafts on the server: {why}");
                    report.verdict.saw(&retry);
                }
            }
        }
        Ok(())
    }
}
