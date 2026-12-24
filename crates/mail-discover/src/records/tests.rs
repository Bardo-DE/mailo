use super::*;
use crate::servers::Incoming;

const ADDRESS: &str = "someone@example.test";

fn srv(priority: u16, weight: u16, port: u16, target: &str) -> Srv {
    Srv {
        priority,
        weight,
        port,
        target: target.to_owned(),
    }
}

/// The incoming and outgoing servers records come to, as `kind host:port tls`.
fn come_to(records: &[(&str, Srv)], accept: Accept) -> Option<(String, String)> {
    let of = |service: Service| {
        let name = service.name("");
        let records: Vec<Srv> = records
            .iter()
            .filter(|(label, _)| name.starts_with(&format!("{label}.")))
            .map(|(_, record)| record.clone())
            .collect();
        &*records.leak()
    };
    let servers = servers(of, ADDRESS, accept)?;
    let said = |server: &Server| {
        assert_eq!(server.login, ADDRESS);
        format!("{}:{} {:?}", server.at.host, server.at.port, server.at.tls)
    };
    let incoming = match &servers.incoming {
        Incoming::Imap(server) => format!("imap {}", said(server)),
        Incoming::Pop3(server) => format!("pop3 {}", said(server)),
    };
    Some((incoming, said(&servers.smtp)))
}

#[test]
fn a_service_is_at_the_lowest_priority_then_the_heaviest_then_the_first_by_name() {
    let of = |records: &[Srv]| best(records);
    let at = |host: &str, port| Some((host.to_owned(), port));
    assert_eq!(
        of(&[
            srv(20, 0, 993, "backup.example.test."),
            srv(10, 5, 993, "light.example.test."),
            srv(10, 50, 9993, "Heavy.example.test."),
        ]),
        at("heavy.example.test", 9993)
    );
    assert_eq!(
        of(&[
            srv(0, 1, 993, "b.example.test"),
            srv(0, 1, 993, "a.example.test")
        ]),
        at("a.example.test", 993)
    );
    // Decidedly not offered, both ways of saying it.
    assert_eq!(
        of(&[srv(0, 0, 0, "dead.example.test"), srv(0, 0, 993, ".")]),
        None
    );
}

#[test]
fn the_starttls_names_serve_only_where_taken_and_the_implicit_ones_have_nothing() {
    let upgrading = [
        ("_imap", srv(0, 0, 143, "imap.example.test")),
        ("_submission", srv(0, 0, 587, "submit.example.test")),
    ];
    assert_eq!(come_to(&upgrading, Accept::Implicit), None);
    assert_eq!(
        come_to(&upgrading, Accept::StartTls),
        Some((
            "imap imap.example.test:143 StartTlsRequired".to_owned(),
            "submit.example.test:587 StartTlsRequired".to_owned()
        ))
    );
    let implicit = [
        ("_imaps", srv(5, 0, 993, "tls.example.test")),
        ("_submissions", srv(5, 0, 465, "tls.example.test")),
    ];
    let both = [upgrading, implicit].concat();
    assert_eq!(
        come_to(&both, Accept::StartTls),
        Some((
            "imap tls.example.test:993 Implicit".to_owned(),
            "tls.example.test:465 Implicit".to_owned()
        ))
    );
}

#[test]
fn pop3_serves_where_there_is_no_imap_and_never_without_submission() {
    let pop3 = ("_pop3s", srv(0, 5, 995, "pop.example.test"));
    let smtp = ("_submissions", srv(0, 0, 465, "smtp.example.test"));
    let imap = ("_imaps", srv(0, 0, 993, "imap.example.test"));
    let incoming =
        |records: &[(&str, Srv)]| come_to(records, Accept::Implicit).map(|(incoming, _)| incoming);
    assert_eq!(
        incoming(&[pop3.clone(), smtp.clone()]).as_deref(),
        Some("pop3 pop.example.test:995 Implicit")
    );
    assert_eq!(
        incoming(&[pop3.clone(), smtp.clone(), imap.clone()]).as_deref(),
        Some("imap imap.example.test:993 Implicit")
    );
    assert_eq!(incoming(&[pop3, imap]), None);
    assert_eq!(incoming(&[smtp]), None);
}

#[test]
fn exchangers_are_ordered_by_preference_then_name() {
    let mx = |preference, host: &str| Mx {
        preference,
        host: host.to_owned(),
    };
    assert_eq!(
        exchangers(&[
            mx(10, "b.example.test."),
            mx(10, "a.example.test"),
            mx(1, "z.example.test"),
            mx(0, "."),
        ]),
        ["z.example.test", "a.example.test", "b.example.test"]
    );
}

#[test]
fn an_operator_is_each_parent_of_the_exchanger_but_never_the_domain_itself() {
    for (host, domain, want) in [
        ("mx3.hosting.test", "example.test", &["hosting.test"][..]),
        ("a.b.co.uk", "example.test", &["b.co.uk", "co.uk"]),
        ("mx.example.test", "example.test", &[]),
        ("hosting.test", "example.test", &[]),
    ] {
        assert_eq!(operators(host, domain), want, "{host}");
    }
}
