//! Names of hosts and domains, as a stranger's document or DNS wrote them.

/// `text` as a host name: lower case, without the root's dot. `None` for what no host is named:
/// an empty label (the `.` by which DNS says a service is not offered), or a character that could
/// end a name inside a URL.
pub(crate) fn host(text: &str) -> Option<String> {
    let name = text.strip_suffix('.').unwrap_or(text).to_ascii_lowercase();
    let label = |label: &str| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    };
    (name.len() <= 253 && name.split('.').all(label)).then_some(name)
}

/// The domain of `address`: what follows its last `@` (a quoted local part may contain one), with
/// something before it.
pub(crate) fn domain_of(address: &str) -> Option<String> {
    let (local, domain) = address.rsplit_once('@')?;
    if local.is_empty() {
        return None;
    }
    host(domain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_is_whole_labels_in_lower_case() {
        for (text, want) in [
            ("Mail.Example.TEST.", Some("mail.example.test")),
            ("mx_1.example.test", Some("mx_1.example.test")),
            ("192.0.2.1", Some("192.0.2.1")),
            (".", None),
            ("", None),
            ("a..b", None),
            ("-a.test", None),
            ("evil@host.test", None),
            ("host.test/path", None),
            ("host.test:993", None),
            ("bad domain", None),
        ] {
            assert_eq!(host(text).as_deref(), want, "{text:?}");
        }
    }

    #[test]
    fn the_domain_of_an_address_is_after_the_last_at_sign() {
        for (address, want) in [
            ("me@Example.TEST", Some("example.test")),
            ("\"a@b\"@example.test", Some("example.test")),
            ("", None),
            ("no-at", None),
            ("@example.test", None),
            ("me@", None),
            ("me@bad domain", None),
        ] {
            assert_eq!(domain_of(address).as_deref(), want, "{address:?}");
        }
    }
}
