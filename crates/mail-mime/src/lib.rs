//! MIME parsing and building, in mailo's vocabulary. Pure: bytes in, domain values out.
//!
//! What a message's headers say on their own (list headers, authentication results, receipt
//! requests, `mailto:` links, the header block as bytes) is the library `mail-headers`'s, and the
//! BIMI record `mail-bimi`'s: neither knows `mail-domain`. This crate is what turns parsed parts
//! into mailo's own values (`Parsed`, `Posting`, a drafted message, a Graph body, the
//! reconstructed message of an IMAP fetch) and back.
//!
//! Its own crate because these are not protocol machines — they have no [`IoNeed`] and no
//! state — and because `mail-app` must be able to read and build messages without depending on `mail-proto`.
//! What a parsed message shows (sanitizing, blocks, the printed page) is `mail-reader`'s.
//!
//! [`IoNeed`]: https://docs.rs/mailo-proto

pub mod build;
pub mod error;
mod flowed;
pub mod graph;
pub mod imip;
pub mod inline;
pub mod mdn;
pub mod parse;
pub mod reconstruct;
pub mod stamp;

pub use build::{
    Disclosure, Posting, Resending, base64_len, build, draft_copy, draft_message_id, posting,
    resent,
};
pub use error::MimeError;
pub use flowed::{Delsp, Flowed, unflow};
pub use graph::{GraphBody, GraphDraft, GraphImportance, graph_draft};
pub use imip::{CalendarPart, CalendarReply, calendar_part, calendar_reply};
pub use inline::{
    EmbeddedImage, INLINE_BUDGET, drawn_from, embed_inline, embed_inline_listed, embeddable,
};
pub use mdn::{Human, OriginalHeaders, Reporting, Words, receipt};
pub use parse::{Parsed, ParsedPart, RemotePart, parse, parse_reconstructed};
pub use reconstruct::{left_on_server, reconstruct, sections_for};
pub use stamp::with_blind;

/// The README's examples, compiled and run as doctests.
#[doc = include_str!("../README.md")]
#[cfg(doctest)]
pub struct ReadmeDoctests;
