//! A message body as blocks a reader can draw.
//!
//! HTML is tokenized with the same html5ever ammonia used to serialize it (this crate's
//! `html5ever` is pinned to ammonia's, as `email-sanitize`'s is: see Cargo.toml). A different
//! generation of the parser reading the sanitizer's output is where mutation XSS lives.
//! There is no DOM and no `Block::Raw`: the only markup that leaves this
//! module is what these types can say.

mod heaviness;
mod html;
mod image;
mod kind;
mod limits;
pub(in crate::reader) mod linkify;
mod machine;
mod parse;
mod style;
mod text;
mod tracking;
mod url;

pub use html::{is_mapped, mapped_tags};
pub(crate) use image::is_spacer;
pub(crate) use kind::first_strong;
pub use kind::{Action, Block, Dir, Document, ImgSrc, Inlined, ListKind, Shape, Span};
pub use limits::{Limits, Reached};
pub(crate) use parse::{draft_blocks, from_html_describing, from_text_keeping_lines};
pub use parse::{from_html, from_text};
pub(crate) use style::allowed as allowed_style;
pub use style::{Align, FontFace, FontKind, ParaStyle, RunStyle, TextColor, TextSize};

pub use url::{LINK_REL, LINK_TARGET, SafeUrl, UnsafeUrl};
