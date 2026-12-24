//! What mailo hands the router's index: one `org.bardo.Intents1.Index.Push` batch.
//!
//! The router keeps what each app pushes and searches it as the person types, without asking the
//! app (`action-core`'s `IndexBatch` and `IndexEntry`). Its keys and units are bare strings and
//! numbers; which Spaces may find an entry is adjacently tagged, like the rest of the router's JSON.

use mail_core::findable::{Findable, Kind};
use serde::Serialize;

/// One push: what is new or changed, and what is gone, in the epoch the last `Reset` started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IndexBatch {
    /// The epoch.
    pub epoch: u64,
    /// What is new or changed.
    pub upserts: Vec<IndexEntry>,
    /// The keys of what is gone, of any kind.
    pub removals: Vec<String>,
}

/// One thing the router may find. Its words are plain text: the router labels them from the
/// trust the manifest declares for the kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IndexEntry {
    /// The key the kind's intents name it by.
    pub key: String,
    /// `mail.thread` or `mail.contact`.
    pub kind: String,
    /// Its title.
    pub title: String,
    /// Its subtitle.
    pub subtitle: String,
    /// More words that find it.
    pub keywords: Vec<String>,
    /// When it last changed, in seconds since the Unix epoch.
    pub updated: i64,
    /// Which Spaces may find it.
    pub space: SpaceScope,
}

/// Which of the desktop's Spaces may find an entry. Mail's Spaces are views inside its window,
/// not the desktop's, so every entry is found in all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum SpaceScope {
    /// Every Space, and outside them.
    Any,
}

/// The kind the manifest names a findable thing's kind by, whose intents key it the same way.
pub fn kind_of(kind: Kind) -> &'static str {
    match kind {
        Kind::Conversation => "mail.thread",
        Kind::Contact => "mail.contact",
    }
}

impl IndexEntry {
    /// The entry for `found`.
    pub fn of(found: &Findable) -> IndexEntry {
        IndexEntry {
            key: found.key.clone(),
            kind: kind_of(found.kind).to_owned(),
            title: found.title.clone(),
            subtitle: found.subtitle.clone(),
            keywords: found.keywords.clone(),
            updated: found.updated.as_second(),
            space: SpaceScope::Any,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A batch as `action-core`'s `IndexBatch` reads it and writes it back, byte for byte: the fixture
    /// was read into that type and written out again by it, and came back the same.
    const INDEX_BATCH: &str = r#"{"epoch":7,"upserts":[{"key":"00000000-0000-0000-0000-000000007001","kind":"mail.thread","title":"Lunch on Friday","subtitle":"Ada Lovelace, Grace Hopper","keywords":["ada@example.test","Ada Lovelace","Work"],"updated":1700000000,"space":{"kind":"any"}},{"key":"ada@example.test","kind":"mail.contact","title":"Ada Lovelace","subtitle":"ada@example.test","keywords":[],"updated":1700000060,"space":{"kind":"any"}}],"removals":["grace@example.test","00000000-0000-0000-0000-000000007002"]}"#;

    #[test]
    fn an_index_batch_is_written_as_the_router_reads_it() {
        use mail_core::findable::{Findable, Kind};
        let at = |secs| jiff::Timestamp::from_second(secs).expect("a time");
        let thread = mail_domain::ThreadId::from_uuid(uuid::Uuid::from_u128(0x7001));
        let gone = mail_domain::ThreadId::from_uuid(uuid::Uuid::from_u128(0x7002));
        let conversation = Findable {
            kind: Kind::Conversation,
            key: thread.to_string(),
            title: "Lunch on Friday".to_owned(),
            subtitle: "Ada Lovelace, Grace Hopper".to_owned(),
            keywords: vec![
                "ada@example.test".to_owned(),
                "Ada Lovelace".to_owned(),
                "Work".to_owned(),
            ],
            updated: at(1_700_000_000),
        };
        let contact = Findable {
            kind: Kind::Contact,
            key: "ada@example.test".to_owned(),
            title: "Ada Lovelace".to_owned(),
            subtitle: "ada@example.test".to_owned(),
            keywords: vec![],
            updated: at(1_700_000_060),
        };
        let batch = IndexBatch {
            epoch: 7,
            upserts: vec![IndexEntry::of(&conversation), IndexEntry::of(&contact)],
            removals: vec!["grace@example.test".to_owned(), gone.to_string()],
        };
        assert_eq!(serde_json::to_string(&batch).expect("json"), INDEX_BATCH);
    }
}
