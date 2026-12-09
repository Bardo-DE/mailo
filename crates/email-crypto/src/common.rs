//! What OpenPGP and S/MIME share: how much of a message a signature covers, and the random
//! number generator both take.

/// How much of a message a signature covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Coverage {
    /// The whole body.
    Whole,
    /// Only part of it: a signed part beside unsigned ones, such as a mailing list's footer or
    /// text around an inline signed block. The unsigned rest could say anything.
    Part,
}

/// What both formats need of a random number generator: the OS generator in an application, a
/// seeded one in a test.
///
/// Every `rand` 0.8 `RngCore + CryptoRng` is one (0.8 is the version rPGP and RustCrypto build
/// on). The trait is sealed: it names the bound once, and is not for implementing.
pub trait Rng: rand::RngCore + rand::CryptoRng + sealed::Sealed {}
impl<T: rand::RngCore + rand::CryptoRng> Rng for T {}

mod sealed {
    pub trait Sealed {}
    impl<T: rand::RngCore + rand::CryptoRng> Sealed for T {}
}
