use super::*;

/// Lines shaped as the program's own `log::` calls write them, with what a server, a disk or a
/// hostile sender could put in them, and the things that must not come through.
#[test]
fn nothing_that_says_who_or_what_gets_through() {
    let cases: &[(&str, &[&str])] = &[
        (
            "ada.lovelace@example.com: the server refused the password",
            &["ada", "lovelace", "example"],
        ),
        (
            "new mail for Ada Lovelace <ada@example.com> could not be announced: timed out",
            &["Ada", "Lovelace", "example"],
        ),
        (
            "Archive to Clients/Acme Holdings: NO [TRYCREATE] no such mailbox \"Acme Holdings\"",
            &["Clients", "Acme", "Holdings", "TRYCREATE"],
        ),
        (
            "/home/ada/.config/mailo/My Accounts/settings.toml: No such file or directory; using the defaults",
            &["ada", ".config", "Accounts/", "settings.toml"],
        ),
        (
            "what is left of /home/ada/Tax Return For Bank/mail.db does not open: database is locked",
            &["ada", "Tax", "Return", "Bank", "mail.db"],
        ),
        (
            r"C:\Users\Ada Lovelace\AppData\mailo: permission denied",
            &["Ada", "Lovelace", "AppData", "Users"],
        ),
        (
            "~/Documents/Divorce papers/mail.mbox: unexpected end of file",
            &["Documents", "Divorce", "papers"],
        ),
        (
            "brand logos: no resolver: lookup of mx1.internal.acme.corp failed for 10.12.0.7 and fe80::1ff:fe23:4567:890a",
            &["mx1", "internal", "acme", "corp", "10.12", "fe80", "890a"],
        ),
        (
            "JMAP push: error sending request for url (https://jmap.acme.corp/push?token=abc123def)",
            &["acme", "https", "abc123def", "token="],
        ),
        (
            "Microsoft Graph's answer could not be read: Bearer eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiIx.sig-nature",
            &["eyJ", "sig-nature"],
        ),
        (
            "the key sk_live_4eC39HqLyjWZpL and 9f86d081884c7d659a2feaa0c55ad015 were rejected",
            &["sk_live", "4eC39", "9f86d081"],
        ),
        (
            "compose: could not send 'Re: your biopsy results' to the server",
            &["biopsy", "results'"],
        ),
        (
            "compose: \"Offer for \\\"Acme\\\" shares\" was refused",
            &["Offer", "Acme", "shares"],
        ),
        (
            "park: “Quarterly layoffs” could not be saved",
            &["Quarterly", "layoffs"],
        ),
        (
            "a subject that never closes: \"Severance for Grace",
            &["Severance", "Grace"],
        ),
        (
            "opened conversation 0192f6c1-7c4e-7aaa-9b1c-1234567890ab",
            &["0192f6c1", "1234567890ab"],
        ),
        (
            "a one-time code 482913 and a phone 5551234 in a server's answer",
            &["482913", "5551234"],
        ),
        (
            "IMAP LOGIN ada hunter2 rejected by imap.example.org:993",
            &["ada", "hunter2", "example"],
        ),
    ];
    for (line, never) in cases {
        let cleaned = clean(line);
        for part in *never {
            assert!(
                !cleaned.contains(part),
                "{line:?} kept {part:?}: {cleaned:?}"
            );
        }
    }
}

#[test]
fn ordinary_lines_stay_readable() {
    let cases: &[(&str, &str)] = &[
        (
            "the accounts could not be read: database is locked",
            "the accounts could not be read: database is locked",
        ),
        (
            "Microsoft Graph took no report of a message: status 404",
            "Microsoft Graph took no report of a message: status 404",
        ),
        (
            "a sync pass panicked: timed out",
            "a sync pass panicked: timed out",
        ),
        (
            "can't tell whether a mailo watch is running: permission denied",
            "can't tell whether a mailo watch is running: permission denied",
        ),
        (
            "removed 12 unedited opened attachments",
            "removed 12 unedited opened attachments",
        ),
        (
            "the Spaces were not saved: No such file or directory (os error 2)",
            "the Spaces were not saved: No such file or directory (os error 2)",
        ),
        (
            "ada@example.com: connection reset by peer",
            "…: connection reset by peer",
        ),
    ];
    for (line, want) in cases {
        assert_eq!(clean(line), *want, "{line}");
    }
}

#[test]
fn only_the_newest_lines_are_kept_and_they_are_cleaned() {
    let mut recent = Recent::new();
    for number in 0..Recent::KEPT + 5 {
        recent.push(
            "WARN",
            "mail_core",
            &format!("ada@example.com {}", number % 7),
        );
    }
    let lines = recent.lines();
    assert_eq!(lines.len(), Recent::KEPT);
    assert_eq!(
        lines.first().map(String::as_str),
        Some("WARN mail_core: … 5")
    );
    assert!(lines.iter().all(|line| !line.contains("example")));
}
