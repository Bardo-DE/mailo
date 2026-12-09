//! The seams to rPGP: its errors and its identifiers as this crate's.

use super::{Fingerprint, KeyId};
use crate::Error;

pub(super) fn pgp_error(e: pgp::errors::Error) -> Error {
    Error::openpgp(e.to_string())
}

pub(super) fn convert_fingerprint(fp: &pgp::types::Fingerprint) -> Option<Fingerprint> {
    Fingerprint::try_from(fp.as_bytes()).ok()
}

pub(super) fn convert_key_id(id: &pgp::types::KeyId) -> KeyId {
    let mut bytes = [0u8; 8];
    // A key id is eight bytes by construction; a shorter slice leaves the rest zero.
    let raw: &[u8] = id.as_ref();
    for (to, from) in bytes.iter_mut().zip(raw) {
        *to = *from;
    }
    KeyId::from(bytes)
}
