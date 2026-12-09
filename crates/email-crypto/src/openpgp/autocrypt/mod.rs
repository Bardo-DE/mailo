//! Autocrypt Level 1 headers: `Autocrypt:` on the outside of a message, `Autocrypt-Gossip:`
//! inside an encrypted one.
//!
//! A header is `attribute=value` pairs separated by `;`: `addr`, optionally `prefer-encrypt`,
//! and `keydata`, the sender's public key in base64. An attribute whose name begins with `_` is
//! optional and ignored; any other unknown attribute makes the whole header unusable, which is
//! how the spec leaves room to add critical ones later.

// The preference is a plain value, there with no format on; reading and writing a header needs
// the keys.
#[cfg(feature = "openpgp")]
mod header;
mod preference;

#[cfg(feature = "openpgp")]
pub(super) use header::gossip_of;
#[cfg(feature = "openpgp")]
pub use header::{Header, with_field};
pub use preference::PreferEncrypt;
