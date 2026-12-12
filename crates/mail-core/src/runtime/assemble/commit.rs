//! The reads and puts that come before the middle stage.
//!
//! [`gather`] puts the blobs (idempotent: the same bytes are the same blob) and asks the store
//! the questions threading will ask. Writing the resolved batch is [`super::Assembly::write`].

use super::parse::Parsed;
use super::resolve::ThreadIndex;
use mail_domain::AccountId;
use mail_domain::{RemoteRef, RfcMessageId};
use mail_store::{StoreError, Write, blob, message, remote};
use std::collections::HashMap;

/// A message to gather for: its bytes, what they parse to, and where a server holds it.
pub(super) struct Gather<'a> {
    pub raw: &'a [u8],
    pub parsed: &'a Parsed,
    pub remote: Option<&'a RemoteRef>,
}

/// Store every blob the batch holds (each message, and each attachment held in it) and ask the
/// store what threading needs to know about the batch. The caller commits.
///
/// A blob is named by its bytes, so the batch's resolution names them without being told where
/// they went, and a blob stored with no row to name it is the sweep's to take back.
pub(super) async fn gather(
    write: &mut Write,
    account: &AccountId,
    batch: &[Gather<'_>],
) -> Result<ThreadIndex, StoreError> {
    let blobs: HashMap<blake3::Hash, &[u8]> = batch
        .iter()
        .flat_map(|item| {
            let parts = item
                .parsed
                .fields
                .attachments
                .iter()
                .zip(&item.parsed.part_digests)
                .filter_map(|(part, digest)| Some((((*digest)?), part.bytes.as_slice())));
            std::iter::once((item.parsed.digest, item.raw)).chain(parts)
        })
        .collect();
    for bytes in blobs.into_values() {
        blob::put(write, bytes).await?;
    }
    thread_index(write, account, batch).await
}

/// What the store holds that the threading of `batch` asks about: the conversation of each
/// `Message-ID` the batch names, of each server thread id it was given, and the thread id held
/// against each address.
async fn thread_index(
    write: &mut Write,
    account: &AccountId,
    batch: &[Gather<'_>],
) -> Result<ThreadIndex, StoreError> {
    let held = crate::read::each(
        batch.iter().filter_map(|item| item.remote),
        async |remote| {
            Ok::<_, StoreError>(
                remote::thread_id_of(write, account, remote)
                    .await?
                    .map(|thrid| (remote.clone(), thrid)),
            )
        },
    )
    .await
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;
    let provider_of: HashMap<RemoteRef, String> = held.into_iter().flatten().collect();
    // Each thread id once: several messages of a conversation arrive in one batch.
    let thrids: Vec<String> = provider_of
        .values()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let rfc_ids: Vec<RfcMessageId> = ThreadIndex::rfc_ids_asked(batch.iter().map(|item| item.parsed));
    let known = message::threads_known(write, account, &rfc_ids, &thrids).await?;
    Ok(ThreadIndex {
        by_rfc_id: known.by_rfc_id,
        by_provider: known.by_provider,
        provider_of,
    })
}
