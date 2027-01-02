//! Whose mail a list of senders means: one address, or everyone at one domain, written
//! `ada@example.com` or `@example.com`. The blocked senders, the senders whose pictures load and
//! the senders not warned about are all lists of these.
//!
//! A domain is that domain and nothing else: `@example.com` is not `mail.example.com`,
//! `notexample.com` or `example.com.evil.net`. Whoever runs a subdomain is not always whoever runs
//! the domain, so one is listed by its own name. A domain anyone may have an address at
//! ([`crate::providers::public_mailbox`]) can't be listed whole, and one written into a list by
//! hand matches nobody.

use crate::address::EmailAddress;
use crate::providers::public_mailbox;
use std::fmt;

/// Why typed text names no sender.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatternError {
    /// Nothing was typed.
    Blank,
    /// Neither an address nor `@` and a domain.
    NotASender(String),
    /// The domain is one anyone may have an address at.
    PublicDomain(String),
}

impl fmt::Display for PatternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PatternError::Blank => f.write_str("nothing was typed"),
            PatternError::NotASender(typed) => {
                write!(f, "{typed:?} is not an address or an @domain")
            }
            PatternError::PublicDomain(domain) => write!(
                f,
                "anyone can have an address at {domain}, so only single addresses there can be \
                 listed"
            ),
        }
    }
}

impl std::error::Error for PatternError {}

/// One entry of a list of senders, in lower case.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SenderPattern {
    /// `ada@example.com`.
    Address(String),
    /// `example.com`, written `@example.com`.
    Domain(String),
}

impl SenderPattern {
    /// The entry `typed` is: an address, or `@` and a domain that not anyone may have an address
    /// at.
    pub fn parse(typed: &str) -> Result<Self, PatternError> {
        let typed = typed.trim();
        if typed.is_empty() {
            return Err(PatternError::Blank);
        }
        let refused = || PatternError::NotASender(typed.to_owned());
        if let Some(domain) = typed.strip_prefix('@') {
            let domain = comparable(domain);
            if !a_domain(&domain) {
                return Err(refused());
            }
            if public_mailbox(&domain) {
                return Err(PatternError::PublicDomain(domain));
            }
            return Ok(SenderPattern::Domain(domain));
        }
        let address: EmailAddress = typed.parse().map_err(|_| refused())?;
        Ok(SenderPattern::of(&address))
    }

    /// The entry for exactly `address`.
    pub fn of(address: &EmailAddress) -> Self {
        SenderPattern::Address(address.key())
    }

    /// The entry for everyone at `address`'s domain; `None` where anyone may have an address
    /// there, or it is no domain name.
    pub fn domain_of(address: &EmailAddress) -> Option<Self> {
        SenderPattern::parse(&format!("@{}", address.domain())).ok()
    }

    /// Whether mail from `email` is this sender's.
    pub fn matches(&self, email: &str) -> bool {
        let email = email.trim();
        match self {
            SenderPattern::Address(address) => address.eq_ignore_ascii_case(email),
            SenderPattern::Domain(domain) => email
                .rsplit_once('@')
                .is_some_and(|(local, theirs)| !local.is_empty() && comparable(theirs) == *domain),
        }
    }
}

impl std::str::FromStr for SenderPattern {
    type Err = PatternError;

    fn from_str(typed: &str) -> Result<Self, PatternError> {
        SenderPattern::parse(typed)
    }
}

/// The entry as a list keeps and shows it.
impl fmt::Display for SenderPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SenderPattern::Address(address) => f.write_str(address),
            SenderPattern::Domain(domain) => write!(f, "@{domain}"),
        }
    }
}

/// Whether `email` is a sender `list` names: an entry that is the address, in any case, or the
/// `@domain` it is at. An entry that is neither names nobody.
pub fn listed(list: &[String], email: &str) -> bool {
    let email = email.trim();
    list.iter().any(|entry| {
        entry.eq_ignore_ascii_case(email)
            || SenderPattern::parse(entry).is_ok_and(|pattern| pattern.matches(email))
    })
}

/// A domain as two spellings of it are compared: ASCII (`xn--`), lower case, without the dot that
/// may end a full name.
fn comparable(domain: &str) -> String {
    let domain = domain.trim_end_matches('.');
    // A host reads `%61` as `a`, which no mail server does with an address's domain.
    if domain.contains('%') {
        return domain.to_ascii_lowercase();
    }
    match url::Host::parse(domain) {
        Ok(url::Host::Domain(ascii)) => ascii.trim_end_matches('.').to_owned(),
        // An IP literal, or what is no host at all, is compared as it is written.
        Ok(url::Host::Ipv4(_) | url::Host::Ipv6(_)) | Err(_) => domain.to_ascii_lowercase(),
    }
}

/// Whether `domain` is a name with a dot in it, of labels that hold something.
fn a_domain(domain: &str) -> bool {
    domain.contains('.')
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn domain(typed: &str) -> SenderPattern {
        SenderPattern::parse(typed).expect(typed)
    }

    #[test]
    fn a_domain_is_that_domain_and_no_lookalike_or_subdomain() {
        let shop = domain("@Example.COM");
        assert_eq!(shop.to_string(), "@example.com");
        for theirs in ["ada@example.com", "ADA@EXAMPLE.com", "ada@example.com."] {
            assert!(shop.matches(theirs), "{theirs}");
        }
        for other in [
            "ada@example.com.evil.net",
            "ada@notexample.com",
            "ada@mail.example.com",
            "ada@example.co",
            "ada@example.com@evil.net",
            "example.com@evil.net",
            "ada@exam%70le.com",
            "@example.com",
            "example.com",
            "ada@",
            "",
        ] {
            assert!(!shop.matches(other), "{other}");
        }
    }

    #[test]
    fn a_domain_in_its_own_letters_and_in_punycode_is_one() {
        let written = domain("@bücher.example");
        assert!(written.matches("ada@xn--bcher-kva.example"));
        assert!(written.matches("ada@BÜCHER.example"));
        assert!(!written.matches("ada@bucher.example"));
    }

    #[test]
    fn a_public_mailbox_domain_and_half_typed_text_are_refused() {
        for public in ["@gmail.com", "@Outlook.com", "@yahoo.co.uk"] {
            assert!(
                matches!(
                    SenderPattern::parse(public),
                    Err(PatternError::PublicDomain(_))
                ),
                "{public}"
            );
        }
        for bad in [
            "ada",
            "@",
            "@com",
            "@.com",
            "@a..com",
            "a b@c.d",
            "@exa mple.com",
        ] {
            assert!(
                matches!(SenderPattern::parse(bad), Err(PatternError::NotASender(_))),
                "{bad}"
            );
        }
        assert_eq!(SenderPattern::parse("  "), Err(PatternError::Blank));
        assert_eq!(
            SenderPattern::parse("Fiona@Gmail.com").map(|p| p.to_string()),
            Ok("fiona@gmail.com".to_owned())
        );
    }

    #[test]
    fn a_list_names_by_address_or_domain_and_a_public_domain_in_it_names_nobody() {
        let list = [
            "News@shop.example".to_owned(),
            "@bank.example".to_owned(),
            "@gmail.com".to_owned(),
        ];
        assert!(listed(&list, "news@shop.example"));
        assert!(listed(&list, "anyone@bank.example"));
        assert!(!listed(&list, "anyone@bank.example.evil.net"));
        assert!(!listed(&list, "anyone@shop.example"));
        assert!(!listed(&list, "anyone@gmail.com"));
    }
}
