use crate::{Error, Limit, Result};

/// How much of an untrusted input this crate reads before refusing it.
///
/// The defaults are generous for real mail and cheap to hold against a hostile sender. The
/// functions that take no `Limits` use [`Limits::default`]; those named `*_with` take one.
///
/// Nesting depth is not here: it is fixed (MIME 16 levels, BER 48, certificate chains 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Limits {
    /// The most bytes of one message, key file or certificate file read. Default 64 MiB.
    pub max_input: usize,
    /// The most MIME parts one message may have, counted through every multipart in it. Default
    /// 1000.
    pub max_parts: usize,
    /// The most keys in one key file, certificates in one PEM bundle, or bags in one PKCS#12
    /// file. Default 100.
    pub max_items: usize,
    /// The smallest and largest RSA modulus, in bits, a certificate or private key may carry.
    /// Default 1024 to 8192.
    pub rsa_bits: (usize, usize),
    /// The most key-derivation iterations a PKCS#12 file may ask for: the file chooses the
    /// work, so without a cap it chooses how long a password check burns. Default 10,000,000.
    pub max_kdf_iterations: u32,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_input: 64 * 1024 * 1024,
            max_parts: 1000,
            max_items: 100,
            rsa_bits: (1024, 8192),
            max_kdf_iterations: 10_000_000,
        }
    }
}

impl Limits {
    /// Refuse an input of `len` bytes that is past [`max_input`](Limits::max_input).
    pub(crate) fn check_input(&self, len: usize) -> Result<()> {
        if len > self.max_input {
            return Err(Error::limit(Limit::Input));
        }
        Ok(())
    }

    /// Refuse a count of items past [`max_items`](Limits::max_items).
    #[cfg(any(feature = "openpgp", feature = "smime"))]
    pub(crate) fn check_items(&self, count: usize) -> Result<()> {
        if count > self.max_items {
            return Err(Error::limit(Limit::Items));
        }
        Ok(())
    }

    /// Refuse an RSA modulus of `bits` outside [`rsa_bits`](Limits::rsa_bits).
    #[cfg(feature = "smime")]
    pub(crate) fn check_rsa_bits(&self, bits: usize) -> Result<()> {
        if bits < self.rsa_bits.0 || bits > self.rsa_bits.1 {
            return Err(Error::limit(Limit::RsaBits));
        }
        Ok(())
    }

    /// Refuse a KDF iteration count past [`max_kdf_iterations`](Limits::max_kdf_iterations).
    #[cfg(feature = "smime")]
    pub(crate) fn check_iterations(&self, iterations: u32) -> Result<()> {
        if iterations > self.max_kdf_iterations {
            return Err(Error::limit(Limit::KdfIterations));
        }
        Ok(())
    }
}
