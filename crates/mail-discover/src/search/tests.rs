//! The search over a network that is a table.

use super::*;
use crate::Standing;
use crate::testing::{document, outcomes, server, written};
use mail_domain::presets::{self, MicrosoftAccount};
use mail_domain::providers;
use mail_domain::{AuthPlan, Endpoint, Incoming, OAuthIssuer, Username};
use serde_json::{Value, json};

const ADDRESS: &str = "me@example.test";
const OWN: &str =
    "https://autoconfig.example.test/mail/config-v1.1.xml?emailaddress=me%40example.test";
const WELL_KNOWN: &str = "https://example.test/.well-known/autoconfig/mail/config-v1.1.xml?emailaddress=me%40example.test";
const ISPDB: &str = "https://autoconfig.thunderbird.net/v1.1/example.test";

fn now() -> Timestamp {
    "2026-12-24T12:00:00Z".parse().expect("a time")
}

/// What each URL and name answers, as `testdata/heard.json` writes it: `{"status", "body"}` or
/// `{"fault"}` for a URL, and a list of records, each its numbers and then its host, for `srv
/// <name>` and `mx <domain>`. One that is not here has nothing there.
#[derive(Default)]
struct Net(BTreeMap<String, Value>, Providers);

impl Net {
    fn page(self, url: &str, status: u16, body: &str) -> Self {
        self.put(url, json!({ "status": status, "body": body }))
    }

    fn put(mut self, what: &str, said: Value) -> Self {
        self.0.insert(what.to_owned(), said);
        self
    }

    fn answer(&self, question: Question) -> Answer {
        match question {
            Question::Document(url) => {
                let heard = self.fetch(&url);
                Answer::Document(url, heard)
            }
            Question::Srv(name) => {
                let records = self.records(&format!("srv {name}"), |numbers, target| Srv {
                    priority: numbers[0],
                    weight: numbers[1],
                    port: numbers[2],
                    target,
                });
                Answer::Srv(name, records)
            }
            Question::Mx(domain) => {
                let records = self.records(&format!("mx {domain}"), |numbers, host| Mx {
                    preference: numbers[0],
                    host,
                });
                Answer::Mx(domain, records)
            }
        }
    }

    fn fetch(&self, url: &str) -> Result<Page, Silence> {
        let said = self.0.get(url).ok_or(Silence::Nothing)?;
        match said["fault"].as_str() {
            Some("timed out" | "unreachable") => Err(Silence::Unreachable),
            Some("response too large") => Err(Silence::Unreadable),
            Some(other) => panic!("{url}: a fault with no replay: {other}"),
            None => Ok(Page {
                status: u16::try_from(said["status"].as_u64().expect("a status")).expect("16 bits"),
                body: said["body"].as_str().expect("a body").as_bytes().to_vec(),
            }),
        }
    }

    fn records<T>(
        &self,
        name: &str,
        record: impl Fn(Vec<u16>, String) -> T,
    ) -> Result<Vec<T>, Silence> {
        let said = self.0.get(name).ok_or(Silence::Nothing)?;
        let records = said.as_array().ok_or(Silence::Unreachable)?;
        Ok(records
            .iter()
            .map(|one| {
                let (host, numbers) = one
                    .as_array()
                    .and_then(|one| one.split_last())
                    .expect("a record");
                let numbers = numbers
                    .iter()
                    .map(|n| u16::try_from(n.as_u64().expect("a number")).expect("16 bits"))
                    .collect();
                record(numbers, host.as_str().expect("a host").to_owned())
            })
            .collect())
    }

    /// The whole search, and every question it asked, in order.
    fn run(
        &self,
        address: &str,
        microsoft: PersonalMicrosoft,
    ) -> (Result<Found, Failed>, Vec<Question>) {
        let (mut answers, mut asked) = (Answers::default(), Vec::new());
        loop {
            match search(address, &self.1, microsoft, now(), &answers) {
                Step::Done(result) => return (result.map(|found| *found), asked),
                Step::Ask(questions) => {
                    assert!(!questions.is_empty());
                    for question in &questions {
                        assert!(!asked.contains(question), "asked again: {question:?}");
                    }
                    asked.extend(questions.iter().cloned());
                    answers.extend(questions.into_iter().map(|question| self.answer(question)));
                }
            }
        }
    }

    fn found(&self, address: &str) -> Result<Found, Failed> {
        self.run(address, PersonalMicrosoft::Refused).0
    }

    fn asked(&self, address: &str) -> Vec<Question> {
        self.run(address, PersonalMicrosoft::Refused).1
    }
}

fn mail_at(incoming: (&str, u16, &str), outgoing: (&str, u16, &str), auth: &[&str]) -> String {
    document(&[
        server("imap", incoming, "", auth),
        server("smtp", outgoing, "", auth),
    ])
}

fn password_at(host: &str) -> String {
    mail_at(
        (host, 993, "SSL"),
        (host, 465, "SSL"),
        &["password-cleartext"],
    )
}

fn imap_host(found: &Found) -> &str {
    match &found.preset.plan.incoming {
        Incoming::Imap(Endpoint { host, .. }) => host,
        other => panic!("{other:?}"),
    }
}

fn issuer(found: &Found) -> Option<OAuthIssuer> {
    match &found.preset.plan.auth {
        AuthPlan::OAuth { issuer, .. } => Some(issuer.clone()),
        AuthPlan::Password { .. } => None,
    }
}

fn url(text: &str) -> Question {
    Question::Document(text.to_owned())
}

// ---- every domain written down -------------------------------------------------------------------

/// `testdata/heard.json` is what the network said when each domain was asked (2026-12-24): the
/// servers each configuration document named, the SRV and MX records, and what did not answer. The
/// documents are the facts of the ones heard, written again in the format's least form; a
/// document's own text is its publisher's.
#[test]
fn every_domain_comes_to_the_servers_it_is_written_down_with() {
    let mut recorded: BTreeMap<String, BTreeMap<String, Value>> =
        serde_json::from_str(include_str!("../testdata/heard.json")).expect("the recording");
    let mut wrong = Vec::new();
    for (address, exchanger, want) in outcomes() {
        let (_, domain) = address.split_once('@').expect("an address");
        let net = match exchanger {
            Some(host) => Net::default().put(&format!("mx {domain}"), json!([[10, host]])),
            // A domain the table lists asks nothing, so none is recorded for it.
            None => Net(
                recorded.remove(domain).unwrap_or_default(),
                Providers::default(),
            ),
        };
        let got = written(&net.found(address));
        if got != want {
            wrong.push(format!("{address} {exchanger:?} => {got}"));
        }
    }
    assert!(wrong.is_empty(), "now:\n{}", wrong.join("\n"));
    assert!(
        recorded.is_empty(),
        "recorded, and not asked: {:?}",
        recorded.keys()
    );
}

/// The written table has a line for each domain and each exchanger a provider claims, so the
/// provider table cannot lose one unseen.
#[test]
fn every_domain_and_exchanger_a_provider_claims_is_written_down() {
    let lines: Vec<_> = outcomes()
        .map(|(address, exchanger, _)| {
            let (_, domain) = address.split_once('@').expect("an address");
            (domain, exchanger)
        })
        .collect();
    for provider in providers::all() {
        for domain in &provider.addresses {
            assert!(lines.contains(&(domain, None)), "{domain}");
        }
        for tenants in &provider.tenants {
            let under = format!(".{tenants}");
            assert!(
                lines
                    .iter()
                    .any(|(domain, exchanger)| exchanger.is_none() && domain.ends_with(&under)),
                "{tenants}"
            );
        }
        for theirs in &provider.exchangers {
            let under = format!(".{theirs}");
            assert!(
                lines
                    .iter()
                    .any(|(_, host)| host.is_some_and(|host| host.ends_with(&under))),
                "{theirs}"
            );
        }
    }
}

// ---- what is asked, and in what order --------------------------------------------------------------

#[test]
fn a_domain_the_table_lists_asks_nothing() {
    for address in ["me@gmail.com", "me@fastmail.fm", "me@outlook.com", "nobody"] {
        assert_eq!(Net::default().asked(address), [], "{address}");
    }
}

#[test]
fn the_domains_own_document_is_asked_first_and_stops_the_search() {
    let net = Net::default().page(OWN, 200, &password_at("imap.example.test"));
    let found = net.found(ADDRESS).expect("found");
    assert_eq!(found.source, Source::Autoconfig);
    assert_eq!(imap_host(&found), "imap.example.test");
    assert_eq!(net.asked(ADDRESS), [url(OWN)]);
}

#[test]
fn every_source_is_asked_once_in_order_when_none_has_anything() {
    let net = Net::default().put("mx example.test", json!([[10, "mx3.hosting.test."]]));
    let srv = Service::ALL.map(|service| Question::Srv(service.name("example.test")));
    let mut want = vec![url(OWN), url(WELL_KNOWN), url(ISPDB)];
    want.extend(srv);
    want.push(Question::Mx("example.test".to_owned()));
    want.push(url("https://autoconfig.thunderbird.net/v1.1/hosting.test"));
    assert_eq!(net.asked(ADDRESS), want);
}

#[test]
fn srv_records_serve_when_there_is_no_document() {
    let net = Net::default()
        .put(
            "srv _imaps._tcp.example.test",
            json!([[0, 1, 993, "imap.example.test."]]),
        )
        .put(
            "srv _submissions._tcp.example.test",
            json!([[0, 1, 465, "smtp.example.test."]]),
        );
    let found = net.found(ADDRESS).expect("found");
    assert_eq!(found.source, Source::Srv);
    assert_eq!(imap_host(&found), "imap.example.test");
}

#[test]
fn an_exchanger_nobody_in_the_table_runs_leads_to_its_operators_document() {
    let net = Net::default()
        .put("mx example.test", json!([[10, "mx3.hosting.test."]]))
        .page(
            "https://autoconfig.thunderbird.net/v1.1/hosting.test",
            200,
            &password_at("imap.hosting.test"),
        );
    let found = net.found(ADDRESS).expect("found");
    assert_eq!(found.source, Source::MxAutoconfig);
    assert_eq!(imap_host(&found), "imap.hosting.test");
}

/// RFC 6186 §6: a server only unsigned DNS named is shown before a password goes to it, unless
/// it is under the address's own registered domain or a listed provider's.
#[test]
fn a_server_only_dns_named_is_vouched_for_by_its_domain_or_a_listed_provider() {
    let srv = |imap: &str, smtp: &str| {
        Net::default()
            .put("srv _imaps._tcp.example.test", json!([[0, 1, 993, imap]]))
            .put(
                "srv _submissions._tcp.example.test",
                json!([[0, 1, 465, smtp]]),
            )
    };
    for (imap, smtp, want) in [
        ("imap.example.test.", "example.test.", Standing::Vouched),
        ("imap.gmail.com.", "smtp.gmail.com.", Standing::Vouched),
        (
            "imap.hosting.test.",
            "smtp.hosting.test.",
            Standing::Unvouched,
        ),
        // One stranger's server is enough.
        (
            "imap.example.test.",
            "smtp.hosting.test.",
            Standing::Unvouched,
        ),
        (
            "imap.notexample.test.",
            "smtp.example.test.",
            Standing::Unvouched,
        ),
        (
            "imap.example.test.evil.test.",
            "smtp.example.test.",
            Standing::Unvouched,
        ),
        ("192.0.2.1.", "smtp.example.test.", Standing::Unvouched),
    ] {
        let found = srv(imap, smtp).found(ADDRESS).expect("found");
        assert_eq!(found.source, Source::Srv);
        assert_eq!(found.standing(&Providers::default()), want, "{imap} {smtp}");
    }

    // The same hosts from the domain's own document, fetched over https, need no yes.
    let net = Net::default().page(OWN, 200, &password_at("imap.hosting.test"));
    let found = net.found(ADDRESS).expect("found");
    assert_eq!(found.standing(&Providers::default()), Standing::Vouched);

    // An MX record that chose the document is as unsigned as an SRV record.
    let net = Net::default()
        .put("mx example.test", json!([[10, "mx3.hosting.test."]]))
        .page(
            "https://autoconfig.thunderbird.net/v1.1/hosting.test",
            200,
            &password_at("imap.hosting.test"),
        );
    let found = net.found(ADDRESS).expect("found");
    assert_eq!(found.source, Source::MxAutoconfig);
    assert_eq!(found.standing(&Providers::default()), Standing::Unvouched);
}

#[test]
fn an_exchanger_that_only_looks_like_a_providers_is_nobodys() {
    for host in [
        "notgoogle.com",
        "google.com.example.test",
        "evil-outlook.com",
    ] {
        let net = Net::default().put("mx example.test", json!([[10, host]]));
        assert!(
            matches!(net.found(ADDRESS), Err(Failed::NoServers { .. })),
            "{host}"
        );
    }
}

// ---- which servers do ------------------------------------------------------------------------------

/// A document whose servers take OAuth2 and no password, of no issuer mailo reads mail through, is
/// passed over for the next source; never a password plan at servers that take none.
#[test]
fn an_oauth_only_document_of_no_known_issuer_is_passed_over() {
    let oauth_only = mail_at(
        ("imap.example.test", 993, "SSL"),
        ("smtp.example.test", 465, "SSL"),
        &["OAuth2"],
    );
    let net = Net::default().page(OWN, 200, &oauth_only);
    assert!(matches!(
        net.found(ADDRESS),
        Err(Failed::NoServers {
            gap: Gap::Nothing,
            ..
        })
    ));
    let net = net.page(ISPDB, 200, &password_at("imap.isp.example.test"));
    let found = net.found(ADDRESS).expect("the ISPDB's");
    assert_eq!(imap_host(&found), "imap.isp.example.test");
    assert_eq!(issuer(&found), None);
}

/// OAuth2 of an issuer mailo reads mail through is taken whole. Microsoft's own document submits
/// with STARTTLS, so it is taken only once the later sources had nothing.
#[test]
fn an_oauth_document_of_a_known_issuer_is_that_issuers_account() {
    for (incoming, outgoing, want) in [
        (
            ("imap.gmail.com", 993, "SSL"),
            ("smtp.gmail.com", 465, "SSL"),
            mail_domain::providers::google(),
        ),
        (
            ("outlook.office365.com", 993, "SSL"),
            ("smtp.office365.com", 587, "STARTTLS"),
            mail_domain::providers::microsoft(),
        ),
    ] {
        let net = Net::default().page(OWN, 200, &mail_at(incoming, outgoing, &["OAuth2"]));
        let found = net.found(ADDRESS).expect("found");
        assert_eq!(issuer(&found).as_ref(), want.issuer.as_ref());
        assert_eq!(
            found.preset,
            presets::in_the_browser(want, ADDRESS, now()).unwrap()
        );
    }
}

#[test]
fn a_starttls_only_domain_is_told_so_once_nothing_better_is_found() {
    let starttls = mail_at(
        ("imap.example.test", 143, "STARTTLS"),
        ("smtp.example.test", 587, "STARTTLS"),
        &["password-cleartext"],
    );
    let net = Net::default().page(OWN, 200, &starttls);
    let failed = net.found(ADDRESS).unwrap_err();
    let Failed::NoServers { gap, tried, .. } = &failed else {
        panic!("{failed:?}")
    };
    assert_eq!(*gap, Gap::StartTlsOnly);
    assert!(
        tried.contains("IMAP imap.example.test:143 (STARTTLS)"),
        "{tried}"
    );
    let net = net.page(ISPDB, 200, &password_at("imap.isp.example.test"));
    let found = net.found(ADDRESS).expect("the ISPDB's");
    assert_eq!(imap_host(&found), "imap.isp.example.test");
}

#[test]
fn a_pop3_only_domain_is_read_over_pop3_with_the_login_it_names() {
    let xml = document(&[
        server(
            "pop3",
            ("pop.example.test", 995, "SSL"),
            "%EMAILLOCALPART%",
            &[],
        ),
        server("smtp", ("smtp.example.test", 465, "SSL"), "", &[]),
    ]);
    let found = Net::default()
        .page(OWN, 200, &xml)
        .found(ADDRESS)
        .expect("found");
    let plan = &found.preset.plan;
    assert!(
        matches!(&plan.incoming, Incoming::Pop3 { endpoint, .. } if endpoint.host == "pop.example.test")
    );
    assert!(matches!(
        &plan.auth,
        AuthPlan::Password {
            username: Username::LocalPart,
            ..
        }
    ));
}

// ---- personal Microsoft mailboxes ------------------------------------------------------------------

#[test]
fn a_personal_microsoft_mailbox_is_set_up_only_where_a_client_takes_it() {
    let personal =
        |address: &str| presets::microsoft_for(MicrosoftAccount::Personal, address, now());
    for address in ["me@outlook.com", "me@Hotmail.com", "me@live.com"] {
        let net = Net::default();
        assert!(
            matches!(
                net.found(address),
                Err(Failed::NoServers {
                    gap: Gap::PersonalMicrosoft,
                    ..
                })
            ),
            "{address}"
        );
        let (found, _) = net.run(address, PersonalMicrosoft::Accepted);
        assert_eq!(found.expect(address).preset, personal(address));
    }
    for microsoft in [PersonalMicrosoft::Refused, PersonalMicrosoft::Accepted] {
        let (tenant, _) = Net::default().run("me@contoso.onmicrosoft.com", microsoft);
        assert_eq!(
            tenant.expect("a tenant").preset,
            presets::microsoft_for(
                presets::MicrosoftAccount::Organisation,
                "me@contoso.onmicrosoft.com",
                now()
            )
        );
    }
}

// ---- a miss ----------------------------------------------------------------------------------------

#[test]
fn nothing_answering_at_all_reads_as_offline() {
    let down = |net: Net, what: &str| net.put(what, json!({ "fault": "unreachable" }));
    let mut net = Net::default();
    for url in [OWN, WELL_KNOWN, ISPDB, "mx example.test"] {
        net = down(net, url);
    }
    for service in Service::ALL {
        net = down(net, &format!("srv {}", service.name("example.test")));
    }
    let failed = net.found(ADDRESS).unwrap_err();
    assert!(
        matches!(&failed, Failed::Unreachable { retry: Retry::Now, why, .. } if why.contains("offline")),
        "{failed:?}"
    );
    // One source that did answer, and the computer is not offline.
    let failed = net.page(ISPDB, 404, "").found(ADDRESS).unwrap_err();
    assert!(matches!(failed, Failed::NoServers { .. }), "{failed:?}");
}

#[test]
fn a_miss_lists_every_source_and_what_came_of_it() {
    let no_tls = document(&[
        server("imap", ("imap.example.test", 143, "plain"), "", &[]),
        server("smtp", ("smtp.example.test", 25, "plain"), "", &[]),
    ]);
    let net = Net::default()
        .page(OWN, 503, "")
        .page(WELL_KNOWN, 200, "<html><body>Welcome</body></html>")
        .page(ISPDB, 200, &no_tls)
        .put("mx example.test", json!({ "fault": "unreachable" }));
    assert_eq!(
        net.found(ADDRESS).unwrap_err().to_string(),
        format!(
            "could not find servers for me@example.test: no usable configuration was found\n  \
             {OWN}: not a configuration\n  \
             {WELL_KNOWN}: not a configuration\n  \
             {ISPDB}: names no usable server\n  \
             SRV records for example.test: nothing there\n  \
             MX example.test: no answer"
        )
    );
}

/// A provider of the person's own is found by its domain with nothing asked, and by its
/// exchanger, at the servers its row names; what a document of a built-in one's says is unchanged.
#[test]
fn a_provider_the_person_added_answers_for_its_domain_and_its_exchanger() {
    let added = r#"
        [[provider]]
        id = "home"
        name = "Home Server"
        addresses = ["home.example"]
        exchangers = ["mx.home.example"]
        imap = { host = "imap.home.example", port = 993, tls = "implicit" }
        smtp = { host = "smtp.home.example", port = 465, tls = "implicit" }
    "#;
    let mut net = Net::default().put("mx firm.example", json!([[10, "mx.home.example"]]));
    net.1 = Providers::with(added).expect("a good file");
    let servers = "imap imap.home.example:993 tls | smtp smtp.home.example:465 tls";

    let (own, asked) = net.run("me@home.example", PersonalMicrosoft::Refused);
    assert!(written(&own).contains(servers), "{own:?}");
    assert_eq!(asked, []);
    let hosted = net.found("me@firm.example");
    assert!(written(&hosted).contains(servers), "{hosted:?}");
    let google = net.found("me@gmail.com");
    assert!(written(&google).contains("imap.gmail.com"), "{google:?}");
}
