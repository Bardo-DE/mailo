use super::*;
use crate::servers::Incoming;
use crate::testing::{document, server};
use mail_domain::providers;

const ADDRESS: &str = "someone@example.test";

fn read(xml: &str) -> Option<Servers> {
    servers(xml, ADDRESS, Accept::Implicit).expect("a configuration")
}

fn hosts(servers: &Servers) -> (String, String) {
    let (kind, incoming) = match &servers.incoming {
        Incoming::Imap(server) => ("imap", server),
        Incoming::Pop3(server) => ("pop3", server),
    };
    let at = |at: &mail_domain::Endpoint| format!("{}:{}", at.host, at.port);
    (format!("{kind} {}", at(&incoming.at)), at(&servers.smtp.at))
}

fn smtp() -> String {
    server("smtp", ("smtp.example.test", 465, "SSL"), "", &[])
}

/// What `imap` entries beside a good SMTP one come to: the host chosen, if any.
fn chosen(incoming: &[String]) -> Option<String> {
    let xml = document(&[incoming, &[smtp()]].concat());
    read(&xml).map(|servers| hosts(&servers).0)
}

#[test]
fn the_urls_are_the_domains_own_then_the_ispdbs_which_is_never_sent_the_address() {
    assert_eq!(
        urls("example.test", ADDRESS),
        [
            "https://autoconfig.example.test/mail/config-v1.1.xml?emailaddress=someone%40example.test",
            "https://example.test/.well-known/autoconfig/mail/config-v1.1.xml?emailaddress=someone%40example.test",
            "https://autoconfig.thunderbird.net/v1.1/example.test",
        ]
    );
}

#[test]
fn the_address_in_the_query_is_encoded_so_nothing_in_it_can_end_the_url() {
    for (address, encoded) in [
        ("a.b-c_d~e@x.test", "a.b-c_d~e%40x.test"),
        ("a+b@x.test", "a%2Bb%40x.test"),
        ("a b@x.test", "a%20b%40x.test"),
        ("a&b=c#d?e@x.test", "a%26b%3Dc%23d%3Fe%40x.test"),
        ("é@x.test", "%C3%A9%40x.test"),
    ] {
        let [own, ..] = urls("x.test", address);
        assert_eq!(
            own.split_once("?emailaddress=").map(|(_, query)| query),
            Some(encoded)
        );
    }
}

#[test]
fn the_first_server_with_implicit_tls_and_a_sign_in_is_chosen() {
    let good = || server("imap", ("good.example.test", 993, "SSL"), "", &[]);
    let good_one = Some("imap good.example.test:993".to_owned());
    for passed_over in [
        server("imap", ("a.example.test", 143, "STARTTLS"), "", &[]),
        server("imap", ("a.example.test", 143, "plain"), "", &[]),
        server("imap", ("a.example.test", 993, "NOVEL"), "", &[]),
        // A challenge-response sign-in only.
        server(
            "imap",
            ("a.example.test", 993, "SSL"),
            "",
            &["password-encrypted"],
        ),
        // OAuth2 only, of an issuer nobody here reads mail through.
        server("imap", ("a.example.test", 993, "SSL"), "", &["OAuth2"]),
        server("exchange", ("a.example.test", 443, "SSL"), "", &[]),
        server("imap", ("", 993, "SSL"), "", &[]),
        server("imap", ("evil@host.test", 993, "SSL"), "", &[]),
        server("imap", ("a.example.test", 0, "SSL"), "", &[]),
        "<incomingServer type=\"imap\"><hostname>a.example.test</hostname><port>ninety</port>\
         <socketType>SSL</socketType></incomingServer>"
            .to_owned(),
        // No `socketType` means no TLS.
        "<incomingServer type=\"imap\"><hostname>a.example.test</hostname><port>143</port>\
         </incomingServer>"
            .to_owned(),
    ] {
        assert_eq!(
            chosen(std::slice::from_ref(&passed_over)),
            None,
            "{passed_over}"
        );
        assert_eq!(
            chosen(&[passed_over.clone(), good()]),
            good_one,
            "{passed_over}"
        );
    }
    let second = server("imap", ("second.example.test", 993, "SSL"), "", &[]);
    assert_eq!(chosen(&[good(), second]), good_one);
}

#[test]
fn tls_is_read_as_the_formats_ssl() {
    let imap = server("imap", ("imap.example.test", 993, "TLS"), "", &[]);
    assert_eq!(
        chosen(&[imap]).as_deref(),
        Some("imap imap.example.test:993")
    );
}

#[test]
fn pop3_serves_only_when_no_imap_server_will_do() {
    let pop3 = || server("pop3", ("pop.example.test", 995, "SSL"), "", &[]);
    let imap = |socket| server("imap", ("imap.example.test", 993, socket), "", &[]);
    assert_eq!(
        chosen(&[pop3(), imap("STARTTLS")]).as_deref(),
        Some("pop3 pop.example.test:995")
    );
    assert_eq!(
        chosen(&[pop3(), imap("SSL")]).as_deref(),
        Some("imap imap.example.test:993")
    );
}

#[test]
fn a_side_with_no_server_is_no_servers() {
    let imap = server("imap", ("imap.example.test", 993, "SSL"), "", &[]);
    assert_eq!(read(&document(&[imap])), None);
    assert_eq!(read(&document(&[smtp()])), None);
}

#[test]
fn starttls_serves_only_where_it_is_taken_and_nothing_better_is_there() {
    let xml = document(&[
        server("imap", ("imap.example.test", 143, "STARTTLS"), "", &[]),
        server("smtp", ("submit.example.test", 587, "STARTTLS"), "", &[]),
        smtp(),
    ]);
    assert_eq!(read(&xml), None);
    let taken = servers(&xml, ADDRESS, Accept::StartTls)
        .expect("a configuration")
        .expect("servers");
    assert_eq!(
        hosts(&taken),
        (
            "imap imap.example.test:143".to_owned(),
            "smtp.example.test:465".to_owned()
        )
    );
}

#[test]
fn placeholders_in_hosts_and_logins_are_filled_from_the_address() {
    for (raw, want) in [
        ("%EMAILADDRESS%", ADDRESS),
        ("", ADDRESS),
        ("  %EMAILADDRESS%  ", ADDRESS),
        ("%EMAILLOCALPART%", "someone"),
        ("%EMAILLOCALPART%@%EMAILDOMAIN%", ADDRESS),
        ("%EMAILLOCALPART%.%EMAILDOMAIN%", "someone.example.test"),
        ("fixed-login", "fixed-login"),
    ] {
        let imap = server("imap", ("mail.%EMAILDOMAIN%", 993, "SSL"), raw, &[]);
        let servers = read(&document(&[imap, smtp()])).expect("servers");
        let Incoming::Imap(imap) = servers.incoming else {
            panic!("{raw:?}")
        };
        assert_eq!(imap.login, want, "{raw:?}");
        assert_eq!(imap.at.host, "mail.example.test");
    }
}

/// The issuer is the one the document names, else the one a server that lists OAuth2 is at; and
/// nobody's when no server lists it.
#[test]
fn the_issuer_is_named_or_implied_by_a_server_that_takes_its_tokens() {
    let both = ["OAuth2", "password-cleartext"];
    let with = |(imap, smtp): (&str, &str), auth: &[&str], issuer: Option<&str>| {
        let xml = document(&[
            server("imap", (imap, 993, "SSL"), "", auth),
            server("smtp", (smtp, 465, "SSL"), "", auth),
        ]);
        let named = issuer.map(|issuer| format!("<oAuth2><issuer>{issuer}</issuer></oAuth2>"));
        let xml = xml.replace(
            "</clientConfig>",
            &format!("{}</clientConfig>", named.unwrap_or_default()),
        );
        read(&xml).map(|servers| servers.issuer)
    };
    let own = ("imap.example.test", "smtp.example.test");
    let gmail = ("imap.gmail.com", "smtp.gmail.com");
    let lookalike = ("imap.evil-gmail.com", "smtp.evil-gmail.com");
    let microsoft = Some("login.microsoftonline.com");
    assert_eq!(
        with(own, &["OAuth2"], microsoft),
        Some(Some(providers::microsoft()))
    );
    assert_eq!(with(gmail, &both, None), Some(Some(providers::google())));
    assert_eq!(with(lookalike, &both, None), Some(None));
    assert_eq!(with(own, &both, Some("auth.example.test")), Some(None));
    assert_eq!(with(own, &["OAuth2"], Some("auth.example.test")), None);
    assert_eq!(with(own, &["password-cleartext"], microsoft), Some(None));
}

#[test]
fn what_is_not_a_configuration_is_said_so() {
    let bomb = r#"<?xml version="1.0"?>
<!DOCTYPE clientConfig [<!ENTITY a "aaaaaaaaaa"><!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;">]>
<clientConfig><emailProvider><displayName>&b;</displayName></emailProvider></clientConfig>"#;
    for text in [
        "",
        "not xml",
        "<html><body>Welcome</body></html>",
        "<clientConfig version=\"1.1\"/>",
        "<clientConfig><emailProvider>",
        bomb,
    ] {
        assert_eq!(
            servers(text, ADDRESS, Accept::Implicit),
            Err(NotAConfiguration),
            "{text:?}"
        );
    }
}

#[test]
fn a_default_namespace_does_not_hide_the_elements() {
    let imap = server("imap", ("imap.example.test", 993, "SSL"), "", &[]);
    let xml = document(&[imap, smtp()]).replace("<clientConfig ", "<clientConfig xmlns=\"urn:x\" ");
    assert!(read(&xml).is_some());
}
