#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]
#![warn(missing_docs)]

pub mod address;
pub mod authres;
pub mod charset;
pub mod date;
mod error;
pub mod header;
mod https_url;
mod limits;
pub mod list;
pub mod mailto;
pub mod receipt;
pub mod transfer;

pub use address::is_domain;
pub use authres::{AuthResult, AuthenticationResults, Resinfo, Trusted};
pub use charset::{decode_headers, decode_headers_with};
pub use error::{Error, ErrorKind, Limit, Result};
pub use https_url::HttpsUrl;
pub use limits::Limits;
pub use list::{ListHeaders, ListId, ONE_CLICK, Unsubscribe};
pub use mailto::MailtoUri;
pub use receipt::{Mailbox, ReceiptRequest, ReturnPathCheck};
pub use transfer::decode_part;
