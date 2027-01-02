//! MIME parsing and building, in mailo's vocabulary. Pure: bytes in, domain values out.
//!
//! What a message's headers say on their own (list headers, authentication results, receipt
//! requests, `mailto:` links, the header block as bytes) is the library `email-headers`'s, and the
//! BIMI record `bimi`'s: neither knows `mail-domain`. This module is what turns parsed parts
//! into mailo's own values (`Parsed`, `Posting`, a drafted message, a Graph body, the
//! reconstructed message of an IMAP fetch) and back.
//!
//! Apart from `mail-proto` because these are not protocol machines — they have no `IoNeed`
//! (`mail_proto`'s) and no state — and because `mail-app` must be able to read and build messages
//! without depending on `mail-proto`.
//! What a parsed message shows (sanitizing, blocks, the printed page) is `mail_logic::reader`'s.

mod alone;
pub mod build;
mod charset;
mod draft_headers;
pub mod error;
mod flowed;
pub mod graph;
pub mod imip;
pub mod inline;
pub mod mdn;
pub mod parse;
pub mod reconstruct;
pub mod stamp;

pub use alone::{Alone, alone};
pub use build::{
    Disclosure, ORIGINAL_CLOSE, ORIGINAL_OPEN, Posting, Resending, base64_len, build, draft_copy,
    draft_message_id, names_cid, plain_as_html, posting, resent,
};
pub use draft_headers::{DraftHeaders, MarkedOriginal, Unheld, draft_headers};
pub use error::MimeError;
pub use flowed::{Delsp, Flowed, unflow};
pub use graph::{GraphBody, GraphDraft, GraphImportance, graph_draft};
pub use imip::{CalendarPart, CalendarReply, calendar_part, calendar_reply};
pub use inline::{EmbeddedImage, INLINE_BUDGET, drawn_from, embed_inline, embed_inline_listed};
pub use mdn::{Human, OriginalHeaders, Reporting, Words, receipt};
pub use parse::{Parsed, ParsedPart, RemotePart, is_stub, may_be_stub, parse, parse_reconstructed};
pub use reconstruct::{left_on_server, reconstruct, sections_for};
pub use stamp::with_blind;
