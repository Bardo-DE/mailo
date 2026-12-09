//! A Verified Mark Certificate vouches for a logo only when every part of it holds: the chain,
//! the dates, the purpose, the domain and the logo's hash. Against a throwaway authority made in
//! `email_crypto::testing::bimi`.

use email_crypto::testing::bimi::*;
use email_crypto::vmc::{Error, same_logo, verify};

#[test]
fn a_mark_certificate_vouches_for_its_logo_only_when_all_of_it_holds() {
    let trusted = authority("Trusted", 10);
    let stranger = authority("Stranger", 20);
    let anchors = [trusted.root.clone()];
    let domains: &[&str] = &["brand.example"];
    let logo = LOGO.as_bytes();

    let good = Mark::new(domains, logo);
    type Case<'a> = (&'a str, Vec<u8>, &'a str, Result<Vec<u8>, Error>);
    let cases: Vec<Case> = vec![
        (
            "good",
            pem(&trusted, &good),
            "brand.example",
            Ok(logo.to_vec()),
        ),
        (
            "good, domain in another case",
            pem(&trusted, &good),
            "Brand.Example",
            Ok(logo.to_vec()),
        ),
        (
            "another domain",
            pem(&trusted, &good),
            "evil-brand.example",
            Err(Error::NotForDomain),
        ),
        (
            "a parent of the named domain",
            pem(&trusted, &good),
            "example",
            Err(Error::NotForDomain),
        ),
        (
            "an authority nobody trusts",
            pem(&stranger, &good),
            "brand.example",
            Err(Error::Untrusted),
        ),
        (
            "a server certificate",
            pem(
                &trusted,
                &Mark {
                    purposes: vec![SERVER_AUTH],
                    ..Mark::new(domains, logo)
                },
            ),
            "brand.example",
            Err(Error::NotForMarks),
        ),
        (
            "expired",
            pem(
                &trusted,
                &Mark {
                    valid: (at(2024, 1, 1), at(2025, 1, 1)),
                    ..Mark::new(domains, logo)
                },
            ),
            "brand.example",
            Err(Error::Expired),
        ),
        (
            "a hash for another logo",
            pem(
                &trusted,
                &Mark {
                    stated_hash: Some(vec![0u8; 32]),
                    ..Mark::new(domains, logo)
                },
            ),
            "brand.example",
            Err(Error::LogoHash),
        ),
        (
            "not a certificate",
            b"-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n".to_vec(),
            "brand.example",
            Err(Error::Unreadable),
        ),
        ("empty", Vec::new(), "brand.example", Err(Error::Unreadable)),
    ];
    for (name, pem, domain, want) in cases {
        assert_eq!(verify(&pem, domain, &anchors, now()), want, "case: {name}");
    }
}

#[test]
fn the_fetched_logo_must_be_the_certified_one() {
    let logo = LOGO.as_bytes();
    assert!(same_logo(logo, logo));
    let other = LOGO.replace("#1a73e8", "#e81a1a");
    assert!(!same_logo(other.as_bytes(), logo));
}
