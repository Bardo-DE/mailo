//! What a problem report says: the version, the system, how many accounts of each kind, and the
//! recent log. Nothing that names a person, an account, a server or a message goes in: the log
//! lines are cleaned before they are kept ([`mail_logic::report`]), and an account is counted,
//! not named.

use crate::copy::help;
use mail_domain::Incoming;

/// The report's text, exactly as it is shown and copied. Mail kept only on this computer has no
/// server and is not counted.
pub fn text<'a>(
    version: &str,
    system: &str,
    accounts: impl IntoIterator<Item = &'a Incoming>,
    log: &[String],
) -> String {
    let (mut imap, mut jmap, mut microsoft, mut pop3) = (0, 0, 0, 0);
    for incoming in accounts {
        match incoming {
            Incoming::Imap(_) => imap += 1,
            Incoming::Jmap { .. } => jmap += 1,
            Incoming::Graph => microsoft += 1,
            Incoming::Pop3 { .. } => pop3 += 1,
            Incoming::Local => {}
        }
    }
    let mut lines = vec![
        help::report_version(version),
        help::report_system(system),
        help::report_accounts(imap, jmap, microsoft, pop3),
        String::new(),
    ];
    if log.is_empty() {
        lines.push(help::REPORT_NO_LOG.to_owned());
    } else {
        lines.push(help::REPORT_LOG.to_owned());
        lines.extend(log.iter().cloned());
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::text;
    use mail_domain::Incoming;

    #[test]
    fn a_report_counts_accounts_and_names_none() {
        let accounts = [Incoming::Graph, Incoming::Graph, Incoming::Local];
        let report = text("1.2.3", "Fedora Linux 44", &accounts, &[]);
        assert!(report.starts_with("mailo 1.2.3\nSystem: Fedora Linux 44\n"));
        assert!(report.contains("Accounts: IMAP 0, JMAP 0, Microsoft 2, POP3 0"));
    }
}
