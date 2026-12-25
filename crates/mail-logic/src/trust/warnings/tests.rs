//! Realistic mail, half of which must draw no warning.

use super::{Correspondent, Finding, Known, Sent, findings};
use crate::auth::Standing;
use crate::trust::{Link, links_of};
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

/// Ada at Acme Corp, who writes to Grace and to a supplier.
fn known() -> Known {
    Known {
        own: vec![email("ada@acmecorp.com")],
        correspondents: vec![
            Correspondent {
                address: email("grace@navy.org"),
                name: Some("Grace Hopper".to_owned()),
            },
            Correspondent {
                address: email("billing@northwind-traders.com"),
                name: None,
            },
        ],
    }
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
        Finding::ImitatesBrand { .. } => "brand",
        Finding::ImitatesDomain { .. } => "domain",
        Finding::ImitatesContact { .. } => "contact",
        Finding::ImitatesOrganisation { .. } => "organisation",
        Finding::LinkLies { .. } => "link",
        Finding::NameHoldsAddress { .. } => "name",
        Finding::FailedChecks { .. } => "failed",
        Finding::RepliesElsewhere { .. } => "reply",
    }
}

fn judged(case: &Case, fine: &[String]) -> Vec<Finding> {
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
    findings(&sent, &known(), fine)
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
            what: "a link that claims a brand's site, from a stranger who passes the checks",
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
            what: "a shop whose name holds a brand's word",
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
            want: &["brand"],
            ..PLAIN
        },
        Case {
            what: "a Cyrillic letter in a brand's domain",
            name: "",
            from: "id@xn--pple-43d.com",
            want: &["brand"],
            ..PLAIN
        },
        Case {
            what: "a brand's name from somebody else, with a link that lies",
            name: "PayPal Security",
            from: "x@random-host.ru",
            standing: Standing::Unsure,
            link: Some(("https://www.paypal.com/verify", "http://evil-host.com/x")),
            want: &["brand", "link"],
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
    for case in &cases {
        let got: Vec<&str> = judged(case, &[]).iter().map(kind).collect();
        assert_eq!(got, case.want, "{}", case.what);
    }
}

#[test]
fn calling_a_sender_fine_holds_for_that_address_and_not_for_failed_checks() {
    let case = Case {
        name: "PayPal",
        from: "x@random-host.ru",
        ..PLAIN
    };
    assert!(judged(&case, &["X@random-host.ru".to_owned()]).is_empty());
    assert!(!judged(&case, &["y@random-host.ru".to_owned()]).is_empty());
    let forged = Case {
        standing: Standing::Failed,
        ..case
    };
    assert!(!judged(&forged, &["x@random-host.ru".to_owned()]).is_empty());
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
