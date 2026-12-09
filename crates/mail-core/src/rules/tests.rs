use mail_logic::rules::server::instant;

#[test]
fn a_date_is_the_start_of_that_day_in_the_readers_zone() {
    let taipei = jiff::tz::Offset::from_seconds(8 * 3600)
        .unwrap()
        .to_time_zone();
    let cases = [
        ("2026-10-08", "2026-10-07T16:00:00Z"),
        ("2026-10-08T09:00", "2026-10-08T01:00:00Z"),
        ("2026-10-08 09:30", "2026-10-08T01:30:00Z"),
    ];
    for (text, want) in cases {
        assert_eq!(instant(text, &taipei).unwrap().to_string(), want, "{text}");
    }
    assert!(instant("next week", &taipei).is_err());
}

#[test]
fn a_vacation_reply_goes_where_the_account_s_server_keeps_one() {
    use mail_domain::presets;
    use mail_logic::rules::server::{AwayServer, away_server};
    let now = jiff::Timestamp::now();
    let manual = presets::Manual {
        imap: mail_domain::Endpoint {
            host: "imap.nowhere.example".to_owned(),
            port: 993,
            tls: mail_domain::Tls::Implicit,
        },
        smtp: mail_domain::Endpoint {
            host: "smtp.nowhere.example".to_owned(),
            port: 465,
            tls: mail_domain::Tls::Implicit,
        },
        login: None,
    };
    let jmap = presets::jmap(
        "me@jmap.example",
        "https://jmap.example/.well-known/jmap".parse().unwrap(),
        mail_domain::HttpAuth::Basic,
    );
    let organisation = presets::microsoft_for(
        presets::MicrosoftAccount::Organisation,
        "me@contoso.example",
        now,
    );
    let personal =
        presets::microsoft_for(presets::MicrosoftAccount::Personal, "me@outlook.com", now);
    let cases = [
        (
            presets::manual("me@nowhere.example", &manual, now).plan,
            Some(AwayServer::Sieve),
        ),
        (jmap.plan, Some(AwayServer::Jmap)),
        (organisation.plan, Some(AwayServer::Graph)),
        // Over IMAP, Microsoft has no ManageSieve and the reply is not set through Graph.
        (personal.plan, None),
    ];
    for (plan, on) in cases {
        assert_eq!(away_server(&plan).ok(), on, "{:?}", plan.incoming);
    }
}
