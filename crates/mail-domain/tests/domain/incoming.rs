//! An account's incoming server as it is stored: the persisted `kind`/`v` shapes, which are
//! read back unchanged, and the host its mail is served from.

use mail_domain::{Endpoint, Incoming, Tls};

const IMAP: &str =
    r#"{"kind":"imap","v":{"host":"imap.example.test","port":993,"tls":"implicit"}}"#;
const IMAP_STARTTLS: &str =
    r#"{"kind":"imap","v":{"host":"imap.example.test","port":143,"tls":"start_tls_required"}}"#;
const POP3: &str =
    r#"{"kind":"pop3","v":{"host":"pop.example.test","port":995,"tls":"implicit","leave":"keep"}}"#;
const POP3_DELETING: &str = r#"{"kind":"pop3","v":{"host":"pop.example.test","port":110,"tls":"start_tls_required","leave":"delete_after_fetch"}}"#;
const LOCAL: &str = r#"{"kind":"local"}"#;
const GRAPH: &str = r#"{"kind":"graph"}"#;
const JMAP: &str = r#"{"kind":"jmap","v":{"session":"https://jmap.example.test/.well-known/jmap","auth":"basic"}}"#;
const JMAP_BEARER: &str = r#"{"kind":"jmap","v":{"session":"https://jmap.example.test/.well-known/jmap","auth":"bearer"}}"#;

/// Every stored form reads, and writes back the same bytes.
#[test]
fn every_stored_incoming_form_round_trips_unchanged() {
    let forms = [
        IMAP,
        IMAP_STARTTLS,
        POP3,
        POP3_DELETING,
        LOCAL,
        GRAPH,
        JMAP,
        JMAP_BEARER,
    ];
    for form in forms {
        let read: Incoming = serde_json::from_str(form).expect(form);
        assert_eq!(serde_json::to_string(&read).unwrap(), form);
    }
}

/// The host mail is served from is read from a JMAP session URL as a URL: without its port, user
/// part or brackets, and in lower case.
#[test]
fn served_from_reads_a_session_url_as_a_url() {
    let jmap = |session: &str| Incoming::Jmap {
        session: session.parse().unwrap(),
        auth: mail_domain::HttpAuth::Basic,
    };
    let cases = [
        (
            "https://mail.example.test/.well-known/jmap",
            Some("mail.example.test"),
        ),
        (
            "https://ada:pw@mail.example.test:8443/jmap",
            Some("mail.example.test"),
        ),
        (
            "https://Mail.Example.Test/jmap?x=1#top",
            Some("mail.example.test"),
        ),
        ("https://[2001:db8::1]:8443/jmap", Some("2001:db8::1")),
    ];
    for (session, want) in cases {
        assert_eq!(jmap(session).served_from().as_deref(), want, "{session:?}");
    }
    let imap = Incoming::Imap(Endpoint {
        host: "imap.example.test".to_owned(),
        port: 993,
        tls: Tls::Implicit,
    });
    assert_eq!(imap.served_from().as_deref(), Some("imap.example.test"));
    assert_eq!(Incoming::Graph.served_from(), None);
    assert_eq!(Incoming::Local.served_from(), None);
}
