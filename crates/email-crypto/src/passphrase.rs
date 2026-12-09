use std::fmt;
use zeroize::Zeroizing;

/// A passphrase or password: wiped from memory when dropped, and never printed.
///
/// For the passphrase of an OpenPGP secret key and the password of a PKCS#12 file. `Debug`
/// prints `Passphrase(<redacted>)`. It is not `Display`, `PartialEq` or `Hash`: nothing should
/// compare or log one.
#[derive(Clone, Default)]
pub struct Passphrase(Zeroizing<String>);

impl Passphrase {
    /// The passphrase's text, to hand to a key derivation. Do not log it.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Whether there is no passphrase: what a key without one, or whose passphrase has not been
    /// asked for yet, is given.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Passphrase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Passphrase(<redacted>)")
    }
}

impl From<String> for Passphrase {
    fn from(text: String) -> Passphrase {
        Passphrase(Zeroizing::new(text))
    }
}

impl From<&str> for Passphrase {
    fn from(text: &str) -> Passphrase {
        Passphrase(Zeroizing::new(text.to_owned()))
    }
}

impl From<&String> for Passphrase {
    fn from(text: &String) -> Passphrase {
        Passphrase::from(text.as_str())
    }
}
