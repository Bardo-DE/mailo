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

#[cfg(any(feature = "openpgp", feature = "smime"))]
mod common;
mod coverage;
#[cfg(any(feature = "openpgp", feature = "smime"))]
mod entity;
// What the formats raise and bound is unused until one of them is on.
#[cfg_attr(
    not(any(feature = "openpgp", feature = "smime")),
    allow(dead_code, reason = "used by the formats, which are features")
)]
mod error;
#[cfg_attr(
    not(any(feature = "openpgp", feature = "smime")),
    allow(dead_code, reason = "used by the formats, which are features")
)]
mod limits;
// The plain types are there with no format on; what needs one is gated inside.
pub mod openpgp;
mod passphrase;
pub mod smime;
#[cfg(feature = "testing")]
#[cfg_attr(docsrs, doc(cfg(feature = "testing")))]
#[doc(hidden)]
pub mod testing;
#[cfg(feature = "serde")]
mod text;
#[cfg(feature = "vmc")]
#[cfg_attr(docsrs, doc(cfg(feature = "vmc")))]
pub mod vmc;

#[cfg(any(feature = "openpgp", feature = "smime"))]
pub use common::Rng;
pub use coverage::Coverage;
pub use error::{Error, ErrorKind, Format, Limit, Result};
#[cfg(any(feature = "openpgp", feature = "smime"))]
pub use jiff::Timestamp;
pub use limits::Limits;
pub use passphrase::Passphrase;
