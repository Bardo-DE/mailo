//! The addresses a person writes from, for telling their own mail from everyone else's.

use mail_domain::EmailAddress;

/// The user's own addresses, across every account and identity, once each.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Own(Vec<EmailAddress>);

impl Own {
    pub fn new(addresses: impl IntoIterator<Item = EmailAddress>) -> Self {
        let mut all: Vec<EmailAddress> = addresses.into_iter().collect();
        all.sort();
        all.dedup();
        Own(all)
    }

    /// Each of them, once.
    pub fn addresses(&self) -> &[EmailAddress] {
        &self.0
    }

    /// Whether `email` is one of them, in any case. Takes anything that reads as text, so an
    /// address a caller holds as a string is looked up without being parsed first.
    pub fn includes(&self, email: impl AsRef<str>) -> bool {
        includes(&self.0, email.as_ref())
    }
}

/// Whether `email` is among `sorted`, which is ordered as [`EmailAddress`] orders: by its bytes
/// without ASCII case.
pub(crate) fn includes(sorted: &[EmailAddress], email: &str) -> bool {
    sorted
        .binary_search_by(|have| {
            have.as_str()
                .bytes()
                .map(|b| b.to_ascii_lowercase())
                .cmp(email.bytes().map(|b| b.to_ascii_lowercase()))
        })
        .is_ok()
}
