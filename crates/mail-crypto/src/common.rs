//! What OpenPGP and S/MIME share: how a message is protected, and how much of it a signature
//! covers.

/// What sealing does to a message: signed, encrypted, or both.
///
/// OpenPGP: signed is RFC 3156 section 5, encrypted section 4, both section 6.2. S/MIME:
/// `multipart/signed` is RFC 8551 section 3.5.3, enveloped-data section 3.3, both section 3.6.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Operation {
    /// Signed: readable by anyone, provably from the sender.
    Sign,
    /// Encrypted to every recipient.
    Encrypt,
    /// Signed, then encrypted.
    SignAndEncrypt,
}

impl Operation {
    /// Whether the message is signed.
    pub fn signs(self) -> bool {
        matches!(self, Operation::Sign | Operation::SignAndEncrypt)
    }

    /// Whether the message is encrypted.
    pub fn encrypts(self) -> bool {
        matches!(self, Operation::Encrypt | Operation::SignAndEncrypt)
    }
}

/// How much of a message a signature covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Coverage {
    /// The whole body.
    Whole,
    /// Only part of it: a signed part beside unsigned ones, such as a mailing list's footer or
    /// text around an inline signed block. The unsigned rest could say anything.
    Part,
}
