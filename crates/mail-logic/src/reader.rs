//! How a received message becomes what is read in mailo. Pure: parsed parts in, markup and blocks
//! out.
//!
//! What a message shows is decided here once, not in every program that draws it: untrusted HTML
//! made safe ([`sanitize`], mailo's policy over `email-sanitize`), lowered to blocks a reader can
//! draw ([`block`]), a reply's quoted tail folded ([`fold`], over `email-quote`), the script a message
//! is written in ([`script`]), its colours in a dark window ([`tone`]), and the printed page
//! ([`print`]).
//! Parsing the bytes into parts is `mail_domain::mime`'s; this starts from its output.
//!
//! The sanitizer and the quote finder are libraries of their own, for any mail program. What is
//! mailo's is here: the names reserved for its own elements, the styles its composer keeps, the
//! words on its fold's toggle, and the frame's document.
//!
//! The sanitizer is built for showing untrusted mail. Its output carries no script, no event
//! handler, no `javascript:` URL, and, with remote images blocked, nothing that fetches from the
//! network.
//!
//! ```
//! use mail_logic::reader::{SanitizePolicy, sanitize};
//! use mail_domain::mime::parse;
//!
//! let raw = b"From: Ada <ada@example.test>\r\n\
//! Subject: Minutes\r\n\
//! Content-Type: text/html; charset=utf-8\r\n\
//! \r\n\
//! <p onclick=\"steal()\">See <img src=\"https://tracker.test/p.gif\"> the notes.</p>\r\n";
//!
//! let message = parse(raw).expect("a message");
//! assert_eq!(message.subject, "Minutes");
//!
//! let html = message.html.expect("an HTML body");
//! let safe = sanitize(&html, SanitizePolicy::CURRENT).expect("within the limits");
//! assert!(!safe.as_str().contains("onclick"));
//! assert!(!safe.as_str().contains("tracker.test"));
//! ```

mod anchors;
pub mod block;
mod fold;
pub mod frame;
mod markup;
mod missing;
pub mod print;
pub mod sanitize;
pub mod script;
pub mod tone;

pub use block::{
    Action, Align, Block, Dir, Document, FontFace, FontKind, ImgSrc, Inlined, LINK_REL,
    LINK_TARGET, Limits, ListKind, ParaStyle, Reached, RunStyle, SafeUrl, Shape, Span, TextColor,
    TextSize, UnsafeUrl, from_html, from_text, is_mapped, mapped_tags,
};
pub(crate) use block::{draft_blocks, first_strong};
pub use frame::{FOUND_CURRENT, FOUND_MARK, FrameBody, FrameWords, Prefer, Source, frame_of};
pub use print::{
    Labels, Options, Pages, Printable, Remote, escape_html, print_with, remote_images,
};
pub use sanitize::{SanitizePolicy, sanitize};
pub use script::{Script, script_of, script_of_parsed};
pub use tone::{Drawing, Tone, drawing_of, needs_plate, toned};
