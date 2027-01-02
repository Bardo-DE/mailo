//! Signatures: several to an identity, kept in Settings, picked in the composer, and changed
//! with From.
//!
//! The store keeps them (`mail_domain::Signature`); this is what the window and the command line
//! do with them. A signature is written in the composer's editor, so it is kept as the editor's
//! HTML and as plain text from the same document, and a message is signed with both: the text
//! in its text part, the HTML in its HTML part. [`doc`] is the signature inside a document.
//!
//! A picture in a signature is held in its HTML. A draft that shows it carries it as an inline
//! picture, put on by `crate::compose::save` however the draft was signed.

use mail_logic::signature::{
    Picture, Placement, holding, over_budget, pictures_of, plain_of, purpose_of, swap,
};

use crate::compose::{DraftError, identity_of, save};
use crate::error::CoreError;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{
    Draft, DraftId, Identity, IdentityId, IsDefault, Signature, SignatureId, SignatureUse,
    UNNAMED_SIGNATURE,
};
use mail_logic::compose::doc::doc_of;
use mail_logic::editor::{Doc, Node, Object, apply, to_flowed, to_html};
use mail_store::{Reads, Store, StoreError, Write, account};

/// The identity's signatures, oldest first.
pub async fn of_identity(store: &Store, identity: IdentityId) -> Result<Vec<Signature>, CoreError> {
    let mut read = store.read().await?;
    Ok(account::signatures(&mut read, identity).await?)
}

/// The identity's default for `purpose`, if it has one that says something.
pub async fn default_for(
    reads: &mut impl Reads,
    identity: IdentityId,
    purpose: SignatureUse,
) -> Result<Option<Signature>, CoreError> {
    Ok(account::default_signature(reads, identity, purpose)
        .await?
        .filter(|signature| !signature.is_blank()))
}

/// Every identity of every account that sends, by account oldest first, with its signatures:
/// what Settings lists.
pub async fn every(reads: &mut impl Reads) -> Result<Vec<(Identity, Vec<Signature>)>, CoreError> {
    let accounts = crate::compose::sending_accounts(reads).await;
    let mut out = Vec::new();
    for (_, owner) in accounts {
        for identity in account::identities(reads, &owner).await? {
            let signatures = account::signatures(reads, identity.id).await?;
            out.push((identity, signatures));
        }
    }
    Ok(out)
}

/// A new, empty signature for `identity` called `name`, or [`UNNAMED_SIGNATURE`] when the name
/// is blank. The identity's first is its default for new mail and for replies, as the one
/// signature an identity had always was.
pub async fn create(
    store: &Store,
    identity: IdentityId,
    name: &str,
) -> Result<Signature, CoreError> {
    let mut write = store.write().await?;
    let first = account::signatures(&mut write, identity).await?.is_empty();
    let default = if first {
        IsDefault::Default
    } else {
        IsDefault::Alternate
    };
    let signature = Signature {
        id: SignatureId::generate(),
        identity,
        name: named(name),
        html: None,
        text: String::new(),
        new_mail: default,
        replies: default,
    };
    account::put_signature(&mut write, &signature).await?;
    write.commit().await?;
    Ok(signature)
}

/// Keep `doc`, as the composer's editor wrote it, as the signature's words: its HTML and its
/// plain text. A document with nothing in it keeps no HTML.
///
/// A picture in `doc` is kept when its bytes are among `added` or the signature holds it
/// already. Any other is left out: its `cid:` names bytes nothing here has, and would be a
/// broken image in every message signed with it. Pictures past what a message's body may carry
/// are refused ([`DraftError::InlineImagesTooBig`]), with nothing written.
pub async fn write(
    store: &Store,
    id: SignatureId,
    doc: &Doc,
    added: &[Picture],
) -> Result<Signature, CoreError> {
    let mut write = store.write().await?;
    let had = held(&mut write, id).await?;
    let mut known = pictures_of(&had);
    known.extend_from_slice(added);
    let mut shown: Vec<Picture> = Vec::new();
    let mut nodes = Vec::with_capacity(doc.nodes.len());
    for node in &doc.nodes {
        if let Node::Object(Object::Image { src, .. }) = node {
            let Some(picture) = src
                .cid()
                .and_then(|cid| known.iter().find(|picture| picture.cid == cid))
            else {
                continue;
            };
            if shown.iter().all(|had| had.cid != picture.cid) {
                shown.push(picture.clone());
            }
        }
        nodes.push(node.clone());
    }
    if over_budget(&shown) {
        return Err(CoreError::from(DraftError::InlineImagesTooBig {
            limit: mail_domain::human_size(mail_domain::mime::INLINE_BUDGET as u64 / 4 * 3),
        }));
    }
    let doc = Doc { nodes };
    let text = plain_of(&doc.nodes);
    let html =
        (!text.trim().is_empty() || !shown.is_empty()).then(|| holding(&to_html(&doc), &shown));
    let signature = Signature { html, text, ..had };
    account::put_signature(&mut write, &signature).await?;
    write.commit().await?;
    Ok(signature)
}

/// Call the signature `name`, or [`UNNAMED_SIGNATURE`] when the name is blank.
pub async fn rename(store: &Store, id: SignatureId, name: &str) -> Result<Signature, CoreError> {
    changed(store, id, |had| Signature {
        name: named(name),
        ..had
    })
    .await
}

/// Make the signature its identity's default for `purpose`, or stop it being, with
/// [`IsDefault::Alternate`]. The default it replaces stops being one.
pub async fn make_default(
    store: &Store,
    id: SignatureId,
    purpose: SignatureUse,
    default: IsDefault,
) -> Result<Signature, CoreError> {
    changed(store, id, |had| match purpose {
        SignatureUse::NewMail => Signature {
            new_mail: default,
            ..had
        },
        SignatureUse::Replies => Signature {
            replies: default,
            ..had
        },
    })
    .await
}

/// Delete the signature, returning it as it was, for [`restore`] to put back.
pub async fn delete(store: &Store, id: SignatureId) -> Result<Signature, CoreError> {
    let mut write = store.write().await?;
    let had = held(&mut write, id).await?;
    account::remove_signature(&mut write, id).await?;
    write.commit().await?;
    Ok(had)
}

/// Put back a signature [`delete`] took: its id, name, words and defaults as they were. A default
/// it was takes that flag back from whichever signature was given it since.
pub async fn restore(store: &Store, had: &Signature) -> Result<(), CoreError> {
    let mut write = store.write().await?;
    account::put_signature(&mut write, had).await?;
    write.commit().await?;
    Ok(())
}

/// The signature `id`, which must be there.
async fn held(reads: &mut impl Reads, id: SignatureId) -> Result<Signature, CoreError> {
    account::signature(reads, id)
        .await?
        .ok_or(StoreError::NotFound { what: "signature" })
        .map_err(CoreError::from)
}

/// The signature `id` as `edit` makes it from what it was, written and returned.
async fn changed(
    store: &Store,
    id: SignatureId,
    edit: impl FnOnce(Signature) -> Signature,
) -> Result<Signature, CoreError> {
    let mut write = store.write().await?;
    let signature = edit(held(&mut write, id).await?);
    account::put_signature(&mut write, &signature).await?;
    write.commit().await?;
    Ok(signature)
}

/// The name a signature is kept under: what was typed, trimmed, or [`UNNAMED_SIGNATURE`].
fn named(name: &str) -> String {
    match name.trim() {
        "" => UNNAMED_SIGNATURE.to_owned(),
        name => name.to_owned(),
    }
}

/// `draft` with its signature made `next`, or taken off with `None`, its text and HTML written
/// again from the document; `draft` as it was when that changes nothing. `known` are the
/// signatures it may have now, which are its identity's, and `inline` the pictures its body shows
/// (`crate::compose::inline_parts`), which the document written again keeps.
///
/// A draft with no HTML is plain text, and stays so: only one that had HTML has it written
/// again, or one given a signature with a picture, which only HTML can show.
pub fn resigned(
    draft: &Draft,
    known: &[Signature],
    next: Option<&Signature>,
    placement: Placement,
    inline: &[mail_domain::mime::ParsedPart],
) -> Draft {
    let mut doc = doc_of(draft, inline);
    let Some((op, _)) = swap(&doc, known, next, placement) else {
        return draft.clone();
    };
    if apply(&mut doc, op).is_err() {
        return draft.clone();
    }
    Draft {
        text: to_flowed(&doc),
        html: (draft.html.is_some() || next.is_some_and(|next| !pictures_of(next).is_empty()))
            .then(|| to_html(&doc)),
        ..draft.clone()
    }
}

/// Send `draft` as `identity` from now on, with that identity's default signature in place of
/// the one it has: the change of From, at the store. A draft already on that identity is left
/// as it is.
///
/// `identity` may be on another account, which the draft then moves to: both columns move
/// together, for the reason [`crate::compose::move_draft_to`] gives.
pub async fn send_as(
    write: &mut Write,
    draft: DraftId,
    account: AccountId,
    identity: Option<IdentityId>,
    now: Timestamp,
) -> Result<Draft, CoreError> {
    let had = crate::read::draft(write, draft)
        .await?
        .ok_or(StoreError::NotFound { what: "draft" })?;
    let next = identity_of(write, account.clone(), identity).await?;
    if had.identity == next.id {
        return Ok(had);
    }
    let purpose = purpose_of(&had);
    let known = mail_store::account::signatures(write, had.identity).await?;
    let signature = default_for(write, next.id, purpose).await?;
    let inline = crate::compose::inline_parts(write, &had).await;
    let moved = Draft {
        account,
        identity: next.id,
        updated: now,
        ..resigned(
            &had,
            &known,
            signature.as_ref(),
            Placement::default(),
            &inline,
        )
    };
    save(write, &moved).await?;
    Ok(moved)
}

#[cfg(test)]
mod tests;
