//! What a commit decides without touching a store: whether what it was decided over still holds,
//! and which blobs the changes that would put things back need kept.

use jiff::Timestamp;
use mail_domain::{Attachment, BlobHash, Change, Expect, Patch, SendState};

/// Whether `expect` still holds of what is stored now: `held` is the draft's last-saved time and
/// send state, or `None` when there is no such draft.
///
/// A draft that is gone, saved since, or in another state than it was read in is not what the
/// decision was made over.
pub fn expected(expect: &Expect, held: Option<(Timestamp, &SendState)>) -> bool {
    match expect {
        Expect::Draft { updated, state, .. } => {
            held.is_some_and(|(now, held)| now == *updated && held == state)
        }
    }
}

/// The blobs `undo` would restore: the bytes of a message it puts back (its raw bytes and the
/// parts held apart) and of a draft's attachments, each once, in the order the changes name them.
///
/// An entry that carries the undo keeps these as long as it is queued, so what the undo needs is
/// still there when it is applied.
pub fn restored_blobs(undo: &Patch) -> Vec<BlobHash> {
    undo.changes
        .iter()
        .flat_map(|change| -> Vec<BlobHash> {
            match change {
                Change::MessageUpsert(message) => message
                    .body
                    .raw()
                    .into_iter()
                    .chain(message.attachments.iter().filter_map(Attachment::blob))
                    .collect(),
                Change::DraftUpsert(draft) => {
                    draft.attachments.iter().map(|file| file.blob).collect()
                }
                _ => Vec::new(),
            }
        })
        .fold(Vec::new(), |mut blobs, blob| {
            if !blobs.contains(&blob) {
                blobs.push(blob);
            }
            blobs
        })
}

#[cfg(test)]
mod tests;
