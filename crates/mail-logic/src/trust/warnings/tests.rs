//! Realistic mail, half of which must draw no warning.

use super::{Correspondent, Finding, Heard, Known, Sent, Vouched, findings};
use crate::auth::Standing;
use crate::trust::{Link, links_of};
use jiff::Timestamp;
use mail_domain::{Address, EmailAddress};

fn email(text: &str) -> EmailAddress {
    text.parse().expect("a test address parses")
}

fn address(name: &str, at: &str) -> Address {
    Address {
        name: (!name.is_empty()).then(|| name.to_owned()),
        email: email(at),
    }
}

/// `messages` from `address` under `name`, the first and the last `days` apart.
fn heard(address: &str, name: &str, messages: u32, days: i64) -> Heard {
    let at = |day: i64| Timestamp::from_second(1_700_000_000 + day * 86_400).expect("an instant");
    Heard {
        address: address.to_owned(),
        name: (!name.is_empty()).then(|| name.to_owned()),
        messages,
        first: at(0),
        last: at(days),
    }
}

/// Ada at Acme Corp.
fn own() -> Vec<EmailAddress> {
    vec![email("ada@acmecorp.com")]
}

/// Ada writes to Grace and to a supplier, and has had mail from a few companies.
fn known() -> Known {
    let correspondents = vec![
        Correspondent {
            address: email("grace@navy.org"),
            name: Some("Grace Hopper".to_owned()),
        },
        Correspondent {
            address: email("billing@northwind-traders.com"),
            name: None,
        },
    ];
    let mail = [
        heard("service@paypal.com", "PayPal", 12, 90),
        heard("ship-confirm@amazon.com", "Amazon.com", 40, 200),
        heard("no_reply@email.apple.com", "Apple", 3, 14),
        heard("no.reply@alerts.chase.com", "Chase Bank", 9, 60),
        // Each under a different person's name: none is GitHub's own.
        heard("notifications@github.com", "Octo Cat", 2, 30),
        heard("notifications@github.com", "Mona Lisa", 3, 40),
        heard("jane.doe@initech.com", "Jane Doe", 5, 30),
        heard("grace@navy.org", "Grace Hopper", 8, 300),
    ];
    Known::new(own(), correspondents, &mail)
}

/// What the table says of one message.
struct Case {
    what: &'static str,
    name: &'static str,
    from: &'static str,
    reply_to: &'static str,
    to: &'static str,
    standing: Standing,
    link: Option<(&'static str, &'static str)>,
    /// The kinds of the findings, worst first; empty for mail that must draw no warning.
    want: &'static [&'static str],
}

const PLAIN: Case = Case {
    what: "",
    name: "",
    from: "",
    reply_to: "",
    to: "ada@acmecorp.com",
    standing: Standing::Passed,
    link: None,
    want: &[],
};

fn kind(finding: &Finding) -> &'static str {
    match finding {
        Finding::ImitatesSender { .. } => "sender",
        Finding::ImitatesDomain { .. } => "domain",
        Finding::ImitatesContact { .. } => "contact",
        Finding::ImitatesOrganisation { .. } => "organisation",
        Finding::LinkLies { .. } => "link",
        Finding::NameHoldsAddress { .. } => "name",
        Finding::FailedChecks { .. } => "failed",
        Finding::RepliesElsewhere { .. } => "reply",
    }
}

fn judged(case: &Case, known: &Known, vouched: &Vouched<'_>) -> Vec<Finding> {
    let from = address(case.name, case.from);
    let reply_to: Vec<Address> = (!case.reply_to.is_empty())
        .then(|| address("", case.reply_to))
        .into_iter()
        .collect();
    let to = [address("", case.to)];
    let links: Vec<Link> = case
        .link
        .map(|(text, href)| Link {
            text: text.to_owned(),
            href: href.to_owned(),
        })
        .into_iter()
        .collect();
    let sent = Sent {
        from: Some(&from),
        reply_to: &reply_to,
        addressed: &to,
        standing: Some(case.standing),
        links: &links,
    };
    findings(&sent, known, vouched)
}

fn check(cases: &[Case], known: &Known) {
    for case in cases {
        let got: Vec<&str> = judged(case, known, &Vouched::default())
            .iter()
            .map(kind)
            .collect();
        assert_eq!(got, case.want, "{}", case.what);
    }
}

#[test]
fn ordinary_mail_draws_no_warning_and_each_trick_draws_its_own() {
    let cases = [
        Case {
            what: "GitHub's notification, answered at another of its domains",
            name: "Octo Cat",
            from: "notifications@github.com",
            reply_to: "reply+abc@reply.github.com",
            to: "repo@noreply.github.com",
            link: Some(("View it on GitHub", "https://github.com/a/b/pull/1")),
            ..PLAIN
        },
        Case {
            what: "a bank's newsletter, its clicks counted by a mailing service",
            name: "Chase",
            from: "news@chase.com",
            link: Some(("www.chase.com/offers", "https://click.mailer-service.net/x")),
            ..PLAIN
        },
        Case {
            what: "a newsletter that names another site, its clicks counted",
            name: "Weekly Reader",
            from: "hello@weeklyreader.org",
            link: Some((
                "www.nytimes.com/article",
                "https://click.mailer-service.net/x",
            )),
            ..PLAIN
        },
        Case {
            what: "a link that claims a known site, from a stranger who passes the checks",
            name: "Notice",
            from: "notice@random-host.ru",
            link: Some(("https://www.paypal.com/verify", "http://evil-host.com/x")),
            want: &["link"],
            ..PLAIN
        },
        Case {
            what: "a mailing list that names the writer and has replies go to them",
            name: "'bob@elsewhere.org' via Team",
            from: "team@lists.example.org",
            reply_to: "bob@elsewhere.org",
            to: "team@lists.example.org",
            standing: Standing::Unsure,
            ..PLAIN
        },
        Case {
            what: "a colleague's private address",
            name: "Grace Hopper",
            from: "grace.h@gmail.com",
            ..PLAIN
        },
        Case {
            what: "an internationalised domain that imitates nobody",
            name: "Jürgen",
            from: "info@xn--mnchen-3ya.de",
            standing: Standing::Unsure,
            ..PLAIN
        },
        Case {
            what: "a shop whose name holds a known sender's word",
            name: "Apple Pie Bakery",
            from: "hello@applepiebakery.com",
            ..PLAIN
        },
        Case {
            what: "an outside vendor's helpdesk, on its own domain",
            name: "Acmecorp IT Support",
            from: "help@vendor.io",
            ..PLAIN
        },
        Case {
            what: "link text that is a file's name, and one wrapped by Safe Links",
            name: "Sam",
            from: "sam@partner.co",
            link: Some((
                "https://www.nytimes.com/a",
                "https://eur01.safelinks.protection.outlook.com/?url=https%3A%2F%2Fwww.nytimes.com%2Fa&data=x",
            )),
            ..PLAIN
        },
        Case {
            what: "digits for letters beside a notice's word",
            name: "Service",
            from: "service@paypa1-billing.com",
            want: &["domain"],
            ..PLAIN
        },
        Case {
            what: "a Cyrillic letter in a known domain",
            name: "",
            from: "id@xn--pple-43d.com",
            want: &["domain"],
            ..PLAIN
        },
        Case {
            what: "a known sender's name from somebody else, with a link that lies",
            name: "PayPal Security",
            from: "x@random-host.ru",
            standing: Standing::Unsure,
            link: Some(("https://www.paypal.com/verify", "http://evil-host.com/x")),
            want: &["sender", "link"],
            ..PLAIN
        },
        Case {
            what: "a supplier's domain with one letter changed",
            name: "Accounts",
            from: "accounts@northwlnd-traders.com",
            want: &["domain"],
            ..PLAIN
        },
        Case {
            what: "the person's own organisation, from a public address",
            name: "Acmecorp IT Support",
            from: "acmecorp.help@gmail.com",
            want: &["organisation"],
            ..PLAIN
        },
        Case {
            what: "a contact's name, asking to be answered elsewhere",
            name: "Grace Hopper",
            from: "grace.h@gmail.com",
            reply_to: "g@collect.net",
            want: &["contact"],
            ..PLAIN
        },
        Case {
            what: "a name that shows another address",
            name: "grace@navy.org",
            from: "x@collect.net",
            want: &["name"],
            ..PLAIN
        },
        Case {
            what: "failed checks, replies sent elsewhere",
            name: "Grace Hopper",
            from: "grace@navy.org",
            reply_to: "g@collect.net",
            standing: Standing::Failed,
            want: &["failed", "reply"],
            ..PLAIN
        },
    ];
    check(&cases, &known());
}

#[test]
fn an_established_sender_is_imitated_by_spelling_or_by_name_with_a_second_sign() {
    let cases = [
        Case {
            what: "a digit for a letter",
            name: "Amazon",
            from: "orders@amaz0n.com",
            want: &["domain"],
            ..PLAIN
        },
        Case {
            what: "the real name beside a notice's words, passing its own checks",
            name: "PayPal",
            from: "x@paypal-secure-login.com",
            want: &["domain"],
            ..PLAIN
        },
        Case {
            what: "the same name under another ending",
            name: "Amazon.it",
            from: "shipping@amazon.it",
            ..PLAIN
        },
        Case {
            what: "the same name under another ending, failing its checks",
            name: "Amazon.it",
            from: "shipping@amazon.it",
            standing: Standing::Failed,
            want: &["domain", "failed"],
            ..PLAIN
        },
        Case {
            what: "the same name under another ending, its link claiming the real site",
            name: "",
            from: "x@paypal.xyz",
            link: Some(("paypal.com", "https://paypal.xyz/login")),
            want: &["domain", "link"],
            ..PLAIN
        },
        Case {
            what: "a known name alone, from another domain",
            name: "PayPal",
            from: "x@random-host.ru",
            ..PLAIN
        },
        Case {
            what: "a known name from a public address",
            name: "PayPal Service",
            from: "x@gmail.com",
            want: &["sender"],
            ..PLAIN
        },
        Case {
            what: "the name a sender writes under, replies sent elsewhere",
            name: "Chase Bank Alerts",
            from: "x@collect.net",
            reply_to: "y@another.net",
            want: &["sender"],
            ..PLAIN
        },
        Case {
            what: "a name that only holds a known one",
            name: "Fiona Apple",
            from: "fiona.apple@gmail.com",
            ..PLAIN
        },
        Case {
            what: "a name a notification service once wrote under",
            name: "Octo Cat",
            from: "octocat@gmail.com",
            ..PLAIN
        },
        Case {
            what: "a person's name, from their private address",
            name: "Jane Doe",
            from: "jd@gmail.com",
            ..PLAIN
        },
    ];
    check(&cases, &known());
}

#[test]
fn the_first_mail_from_a_name_nobody_here_has_heard_of_is_accepted() {
    let cases = [
        Case {
            what: "a fake PayPal before any real one",
            name: "PayPal",
            from: "service@gmail.com",
            reply_to: "x@collect.net",
            ..PLAIN
        },
        Case {
            what: "a lookalike domain before any real one",
            name: "Service",
            from: "service@paypa1-billing.com",
            ..PLAIN
        },
    ];
    check(&cases, &Known::new(own(), Vec::new(), &[]));
}

#[test]
fn a_domain_is_established_by_being_written_to_or_by_enough_mail_over_enough_days() {
    let written = Correspondent {
        address: email("clerk@written.example.com"),
        name: None,
    };
    let known = Known::new(
        own(),
        vec![written],
        &[
            heard("a@twice.org", "", 2, 30),
            heard("a@hasty.org", "", 3, 13),
            heard("a@steady.org", "", 3, 14),
            heard("a@split.org", "", 2, 20),
            heard("b@news.split.org", "", 1, 0),
            heard("a@gmail.com", "", 50, 100),
            heard("a@hotmail.co.uk", "", 50, 100),
        ],
    );
    for (domain, want) in [
        ("acmecorp.com", true),
        ("example.com", true),
        ("steady.org", true),
        ("split.org", true),
        ("twice.org", false),
        ("hasty.org", false),
        ("gmail.com", false),
        ("hotmail.co.uk", false),
    ] {
        assert_eq!(known.established(domain), want, "{domain}");
    }
}

#[test]
fn a_sender_the_person_spoke_for_is_not_questioned_by_name() {
    let case = Case {
        name: "PayPal",
        from: "x@random-host.ru",
        reply_to: "y@collect.net",
        ..PLAIN
    };
    let spoken = ["X@random-host.ru".to_owned()];
    let other = ["y@random-host.ru".to_owned()];
    let fine = Vouched {
        fine: &spoken,
        trusted: &[],
    };
    let trusted = Vouched {
        fine: &[],
        trusted: &spoken,
    };
    let stranger = Vouched {
        fine: &other,
        trusted: &other,
    };
    let forged = Case {
        standing: Standing::Failed,
        ..case
    };
    let unsure = Case {
        standing: Standing::Unsure,
        ..case
    };
    let known = known();
    for (what, case, vouched, want) in [
        ("fine", &case, fine, &[] as &[&str]),
        ("trusted", &case, trusted, &[]),
        ("another address", &case, stranger, &["sender"]),
        ("fine, but failing", &forged, fine, &["failed", "reply"]),
        ("trusted, but unproven", &unsure, trusted, &["sender"]),
    ] {
        let got: Vec<&str> = judged(case, &known, &vouched).iter().map(kind).collect();
        assert_eq!(got, want, "{what}");
    }
}

/// A domain on either list speaks for who its senders are only: not for a lying link, not for a
/// failed check, and for no lookalike of the domain.
#[test]
fn a_domain_spoken_for_never_silences_a_lying_link_or_a_failed_check() {
    let case = Case {
        name: "PayPal",
        from: "x@random-host.ru",
        reply_to: "y@collect.net",
        ..PLAIN
    };
    let listed = ["@random-host.ru".to_owned()];
    let fine = Vouched {
        fine: &listed,
        trusted: &[],
    };
    let trusted = Vouched {
        fine: &[],
        trusted: &listed,
    };
    let lying = Case {
        link: Some(("paypal.com", "https://random-host.ru/login")),
        ..case
    };
    let forged = Case {
        standing: Standing::Failed,
        ..case
    };
    let unsure = Case {
        standing: Standing::Unsure,
        ..case
    };
    let beyond = Case {
        from: "x@random-host.ru.evil.net",
        ..case
    };
    let alike = Case {
        from: "x@notrandom-host.ru",
        ..case
    };
    let known = known();
    for (what, case, vouched, want) in [
        ("fine", &case, fine, &[] as &[&str]),
        ("trusted and passed", &case, trusted, &[]),
        ("fine, with a lying link", &lying, fine, &["link"]),
        ("trusted, with a lying link", &lying, trusted, &["link"]),
        (
            "fine, but failing",
            &forged,
            fine,
            &["sender", "failed", "reply"],
        ),
        ("trusted, but unproven", &unsure, trusted, &["sender"]),
        ("a domain under it", &beyond, fine, &["sender"]),
        ("a lookalike", &alike, fine, &["sender"]),
    ] {
        let got: Vec<&str> = judged(case, &known, &vouched).iter().map(kind).collect();
        assert_eq!(got, want, "{what}");
    }
}

#[test]
fn a_links_text_is_read_as_its_reader_sees_it() {
    assert_eq!(
        links_of("<p><a href='https://a.example/'>www.<b>paypal</b>.com\n</a> and <a>none</a></p>"),
        [Link {
            text: "www.paypal.com".to_owned(),
            href: "https://a.example/".to_owned(),
        }]
    );
}
