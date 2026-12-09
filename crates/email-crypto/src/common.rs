//! What OpenPGP and S/MIME share and only they need: the random number generator both take.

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
