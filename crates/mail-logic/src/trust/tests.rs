//! The spoof table, the link table, and the registered domain they both stand on.

use super::{Destination, Spoof, destination, registered, spoof};

#[test]
fn the_registered_domain_reads_the_public_suffix_list() {
    const CASES: &[(&str, Option<&str>)] = &[
        ("example.com", Some("example.com")),
        ("mail.example.com", Some("example.com")),
        ("MAIL.Example.COM.", Some("example.com")),
        // The naive last-two-labels rule would say `co.uk` for both of these.
        ("mail.example.co.uk", Some("example.co.uk")),
        ("a.b.example.co.uk", Some("example.co.uk")),
        ("co.uk", None),
        ("com", None),
        ("", None),
        ("192.0.2.1", None),
        ("::1", None),
        ("bad..example.com", None),
    ];
    for (host, want) in CASES {
        assert_eq!(registered(host).as_deref(), *want, "host {host:?}");
    }
}

#[test]
fn a_brand_in_the_name_is_checked_against_the_brands_domains() {
    /// (display name, address, the flag as brand and domain)
    type Case = (
        Option<&'static str>,
        &'static str,
        Option<(&'static str, &'static str)>,
    );
    const CASES: &[Case] = &[
        // The brand's own domains, and their subdomains, are genuine.
        (Some("Google"), "no-reply@accounts.google.com", None),
        (Some("Google"), "someone@gmail.com", None),
        (Some("PayPal"), "service@paypal.co.uk", None),
        (Some("Amazon.com"), "ship-confirm@amazon.com", None),
        (Some("Amazon"), "orders@mail.amazon.co.uk", None),
        (
            Some("Microsoft account team"),
            "account-security@microsoft.com",
            None,
        ),
        // Off the list: the flag names the brand and where the mail really came from.
        (
            Some("Google"),
            "security@g00gle-security.xyz",
            Some(("Google", "g00gle-security.xyz")),
        ),
        (
            Some("Google Security"),
            "alert@mail.google.com.evil.example",
            Some(("Google", "evil.example")),
        ),
        (
            Some("PayPal Service"),
            "service@evil-paypal.com",
            Some(("PayPal", "evil-paypal.com")),
        ),
        (
            Some("Apple Support"),
            "id@apple.co.uk.example.com",
            Some(("Apple", "example.com")),
        ),
        (
            Some("Amazon"),
            "orders@amazon.shop.co.uk",
            Some(("Amazon", "shop.co.uk")),
        ),
        // No brand named, as a whole word: nothing to check.
        (Some("Googleplex Cafe"), "hello@cafe.example", None),
        (Some("Dana Okafor"), "dana@example.org", None),
        (None, "security@g00gle-security.xyz", None),
    ];
    for (name, email, want) in CASES {
        let got = spoof(*name, email);
        let want = want.map(|(brand, domain)| Spoof {
            brand,
            domain: domain.to_owned(),
        });
        assert_eq!(got, want, "{name:?} <{email}>");
    }
}

#[test]
fn punctuation_round_an_address_hides_nothing() {
    let texts = [
        "\u{201c}paypal.com\u{201d}",
        "\u{2018}paypal.com\u{2019}",
        "\u{201e}paypal.com\u{201c}",
        "\u{ab}paypal.com\u{bb}",
        "\u{2039}paypal.com\u{203a}",
        "[paypal.com]",
        "{paypal.com}",
        "'paypal.com'",
        "\u{3010}paypal.com\u{3011}",
        "paypal.com\u{2026}",
        "\u{2026}paypal.com",
        "**paypal.com**",
        "see\u{201c}paypal.com\u{201d}now",
        "go\u{2014}paypal.com\u{2014}now",
        "wait\u{2026}paypal.com",
    ];
    for text in texts {
        assert!(
            matches!(
                destination(text, "https://evil.example/"),
                Destination::Lies { ref claims, .. } if claims == "paypal.com"
            ),
            "{text:?}"
        );
    }
}

#[test]
fn a_link_is_checked_against_the_domain_its_text_names() {
    fn web(sub: &str, reg: &str, path: &str) -> Destination {
        Destination::Web {
            scheme: "https://".to_owned(),
            sub: sub.to_owned(),
            registered: reg.to_owned(),
            path: path.to_owned(),
        }
    }
    fn lies(goes: &str, claims: &str) -> Destination {
        Destination::Lies {
            goes_to: goes.to_owned(),
            claims: claims.to_owned(),
        }
    }
    let cases: Vec<(&str, &str, Destination)> = vec![
        // The text names the same registered domain, a subdomain of it included.
        (
            "www.rfc-editor.org",
            "https://www.rfc-editor.org/rfc/rfc1939",
            web("www.", "rfc-editor.org", "/rfc/rfc1939"),
        ),
        (
            "rfc-editor.org",
            "https://datatracker.rfc-editor.org/doc?x=1",
            web("datatracker.", "rfc-editor.org", "/doc"),
        ),
        (
            "Your order at amazon.co.uk",
            "https://www.amazon.co.uk/orders",
            web("www.", "amazon.co.uk", "/orders"),
        ),
        // It names a different one.
        (
            "google.com",
            "https://g00gle-security.xyz/verify",
            lies("g00gle-security.xyz", "google.com"),
        ),
        (
            "https://accounts.google.com/signin",
            "https://accounts.google.com.evil.example/signin",
            lies("evil.example", "google.com"),
        ),
        (
            "paypal.com",
            "https://paypal.com@evil.example/login",
            lies("evil.example", "paypal.com"),
        ),
        // The text is not a domain at all.
        (
            "RFC 1939, section 7",
            "https://www.rfc-editor.org/rfc/rfc1939#section-7",
            web("www.", "rfc-editor.org", "/rfc/rfc1939"),
        ),
        (
            "click here",
            "https://example.com/",
            web("", "example.com", "/"),
        ),
        (
            "notes.txt",
            "https://example.com/n",
            web("", "example.com", "/n"),
        ),
        // A host written with the dot that ends a full name.
        (
            "click here",
            "https://www.paypal.com./login",
            web("www.", "paypal.com", "/login"),
        ),
        // Naming the true target first does not vouch for what else the text names.
        (
            "evil.com paypal.com",
            "https://evil.com/login",
            lies("evil.com", "paypal.com"),
        ),
        // Characters that are not drawn hide nothing.
        (
            "pay\u{200b}pal.c\u{00ad}om\u{fe0f}",
            "https://evil.example/login",
            lies("evil.example", "paypal.com"),
        ),
        // Proofpoint's two ways of wrapping, judged by what they wrap.
        (
            "rfc-editor.org",
            "https://urldefense.proofpoint.com/v2/url?u=https-3A__www.rfc-2Deditor.org_rfc&d=x",
            web("urldefense.", "proofpoint.com", "/v2/url"),
        ),
        (
            "paypal.com",
            "https://urldefense.com/v3/__https://evil.example/login__;!!abc$",
            lies("evil.example", "paypal.com"),
        ),
        // A link wrapped by Safe Links, showing the address it wraps.
        (
            "www.rfc-editor.org",
            "https://eur01.safelinks.protection.outlook.com/?url=https%3A%2F%2Fwww.rfc-editor.org%2F",
            web("eur01.safelinks.protection.", "outlook.com", "/"),
        ),
        (
            "paypal.com",
            "https://eur01.safelinks.protection.outlook.com./?url=https%3A%2F%2Fevil.example%2F",
            lies("evil.example", "paypal.com"),
        ),
        // Barracuda and Cisco, judged by the target their address names.
        (
            "www.rfc-editor.org",
            "https://linkprotect.cudasvc.com/url?a=https%3a%2f%2fwww.rfc-editor.org%2f&c=E,1,x&typo=1",
            web("linkprotect.", "cudasvc.com", "/url"),
        ),
        (
            "paypal.com",
            "https://linkprotect.cudasvc.com/url?a=https%3a%2f%2fevil.example%2f&c=E,1,x",
            lies("evil.example", "paypal.com"),
        ),
        (
            "www.rfc-editor.org",
            "https://secure-web.cisco.com/1abc-DEF_g/https%3A%2F%2Fwww.rfc-editor.org%2Frfc",
            web(
                "secure-web.",
                "cisco.com",
                "/1abc-DEF_g/https%3A%2F%2Fwww.rfc-editor.org%2Frfc",
            ),
        ),
        (
            "paypal.com",
            "https://protect-us.mimecast.com/s/F6rYCAW0?domain=paypal.com",
            lies("mimecast.com", "paypal.com"),
        ),
        // A filter's address that names no target is judged as the filter's.
        (
            "paypal.com",
            "https://protect-eu.mimecast.com/s/F6rYCAW0",
            lies("mimecast.com", "paypal.com"),
        ),
        (
            "paypal.com",
            "https://secure-web.cisco.com/1abc-DEF_g",
            lies("cisco.com", "paypal.com"),
        ),
        (
            "mail me",
            "mailto:dana@example.org",
            Destination::Other("mailto:dana@example.org".to_owned()),
        ),
        (
            "router",
            "http://192.0.2.1/admin",
            Destination::Other("http://192.0.2.1/admin".to_owned()),
        ),
    ];
    for (text, href, want) in cases {
        assert_eq!(destination(text, href), want, "{text:?} → {href}");
    }
}
