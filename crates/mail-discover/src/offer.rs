//! What looking an address up comes to: the part of adding an account that the window and the
//! command line decide alike.
//!
//! [`settle`] reads the answers of the search and the JMAP search that ran side by side; the
//! window runs the same two searches over seams of its own and calls [`settle`] too. Running the
//! searches is `mail_core::discover`'s; what to say about the result, and what to ask, is each
//! front-end's.

use crate::found::{Failed, Found, Gap};

/// What looking an address up came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Looked {
    /// Servers were found for the address. Boxed: it is far larger than the other answers.
    Found(Box<Found>),
    /// Only a JMAP session was found, at this URL.
    Jmap(String),
    /// Nothing usable is published: the servers have to be named.
    Ask(Failed),
    /// A personal Microsoft mailbox, which no longer takes a password.
    PersonalMicrosoft(Failed),
    /// Nothing answered, or the lookup could not be set up.
    Unreachable(Failed),
}

/// The domain of what is typed, when it reads as an address: something before the last `@`, and a
/// dotted name after it. Lowercased.
pub fn typed_domain(typed: &str) -> Option<String> {
    let (local, domain) = typed.trim().rsplit_once('@')?;
    let domain = domain.to_ascii_lowercase();
    (!local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.'))
    .then_some(domain)
}

/// The two searches' answers read together. When both answer, what the autoconfig named is the
/// offer, as it was the first of the two the old form showed.
pub fn settle(found: Result<Found, Failed>, jmap: Option<String>) -> Looked {
    match (found, jmap) {
        (Ok(found), _) => Looked::Found(Box::new(found)),
        (Err(_), Some(session)) => Looked::Jmap(session),
        (Err(failed @ Failed::NoServers { gap, .. }), None) => match gap {
            Gap::PersonalMicrosoft => Looked::PersonalMicrosoft(failed),
            Gap::Nothing | Gap::StartTlsOnly => Looked::Ask(failed),
        },
        (Err(failed @ (Failed::Unreachable { .. } | Failed::Broken(_))), None) => {
            Looked::Unreachable(failed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nothing(gap: Gap) -> Failed {
        Failed::NoServers {
            address: "me@example.test".to_owned(),
            gap,
            tried: "nothing".to_owned(),
        }
    }

    #[test]
    fn only_something_dotted_after_an_at_is_a_domain() {
        assert_eq!(
            typed_domain(" Me@Example.TEST "),
            Some("example.test".to_owned())
        );
        for typed in ["me", "@example.test", "me@host", "me@.test", "me@example."] {
            assert_eq!(typed_domain(typed), None, "{typed}");
        }
    }

    #[test]
    fn a_missing_search_falls_back_to_jmap_and_then_to_what_the_miss_was() {
        let session = || Some("https://jmap.example.test/session".to_owned());
        let no = || None;
        assert_eq!(
            settle(Err(nothing(Gap::Nothing)), session()),
            Looked::Jmap("https://jmap.example.test/session".to_owned())
        );
        for gap in [Gap::Nothing, Gap::StartTlsOnly] {
            assert_eq!(settle(Err(nothing(gap)), no()), Looked::Ask(nothing(gap)));
        }
        assert_eq!(
            settle(Err(nothing(Gap::PersonalMicrosoft)), no()),
            Looked::PersonalMicrosoft(nothing(Gap::PersonalMicrosoft))
        );
        let broken = || Failed::Broken("no client".to_owned());
        assert_eq!(settle(Err(broken()), no()), Looked::Unreachable(broken()));
    }
}
