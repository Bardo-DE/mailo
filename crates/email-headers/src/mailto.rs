//! A `mailto:` URI (RFC 6068), read as the message it asks to have written.
//!
//! Pure: this turns the text of a link into recipients, a subject and a body. Opening a composer
//! on them is the caller's; nothing here sends, and nothing a link says can make anything send.
//!
//! Only `to`, `cc`, `bcc`, `subject` and `body` are read. Every other header field a URI may
//! carry is dropped, as RFC 6068 §3 and §7 advise: a link is written by a stranger, and headers
//! such as `In-Reply-To`, `From` or anything naming a file are not the stranger's to set.

use crate::{Error, ErrorKind, Limit, Limits};

/// What a `mailto:` URI asks for.
///
/// ```
/// let uri: email_headers::MailtoUri =
///     "mailto:ada@example.test?subject=Hello%20there".parse().unwrap();
/// assert_eq!(uri.to, ["ada@example.test"]);
/// assert_eq!(uri.subject, "Hello there");
/// ```
///
/// Any field may be empty: `mailto:?subject=hello` is a well-formed link that names nobody, and
/// the person fills in the rest.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct MailtoUri {
    /// The URI's path, then every `to` field, in order: addr-specs, with no name.
    pub to: Vec<String>,
    /// The `cc` fields.
    pub cc: Vec<String>,
    /// The `bcc` fields.
    pub bcc: Vec<String>,
    /// One line: a line break in the URI becomes a space, since a subject is one header.
    pub subject: String,
    /// Line breaks as `\n`, whatever the URI encoded them as.
    pub body: String,
}

impl std::str::FromStr for MailtoUri {
    type Err = Error;

    /// Read `uri` with [`Limits::default`]; see [`MailtoUri::parse`].
    fn from_str(uri: &str) -> Result<Self, Error> {
        MailtoUri::parse(uri, &Limits::default())
    }
}

impl MailtoUri {
    /// Read `uri`, which must start with the `mailto:` scheme (in any case).
    ///
    /// Refused when it is some other scheme or no URI at all ([`ErrorKind::NotMailto`]), when it
    /// is longer than [`Limits::max_uri`], or when it names more than [`Limits::max_recipients`]
    /// recipients ([`ErrorKind::LimitExceeded`]).
    ///
    /// # Errors
    ///
    /// As above.
    pub fn parse(uri: &str, limits: &Limits) -> Result<Self, Error> {
        let (scheme, rest) = uri
            .trim()
            .split_once(':')
            .ok_or(Error::new(ErrorKind::NotMailto))?;
        if !scheme.eq_ignore_ascii_case("mailto") {
            return Err(Error::new(ErrorKind::NotMailto));
        }
        Self::after_scheme(rest, limits)
    }

    /// Read the part of a `mailto:` URI after the scheme (RFC 6068 §2).
    ///
    /// A field that appears twice: the address lists gather every occurrence, the subject and
    /// body keep the first, so a second one cannot quietly replace what the first said.
    pub(crate) fn after_scheme(rest: &str, limits: &Limits) -> Result<Self, Error> {
        if rest.len() > limits.max_uri {
            return Err(Error::limit(Limit::Uri));
        }
        // A fragment is not part of a `mailto:` (RFC 6068 §2 has none); drop it rather than
        // write it into the last field.
        let rest = rest.split_once('#').map_or(rest, |(before, _)| before);
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let mut out = Self {
            to: recipients(path),
            ..Self::default()
        };
        let (mut subject, mut body) = (None, None);
        for field in query.split('&') {
            let Some((name, value)) = field.split_once('=') else {
                continue;
            };
            match percent_decode(name).to_ascii_lowercase().as_str() {
                "to" => out.to.extend(recipients(value)),
                "cc" => out.cc.extend(recipients(value)),
                "bcc" => out.bcc.extend(recipients(value)),
                "subject" if subject.is_none() => subject = Some(percent_decode(value)),
                "body" if body.is_none() => body = Some(percent_decode(value)),
                _ => {}
            }
        }
        out.subject = one_line(&subject.unwrap_or_default());
        out.body = body
            .unwrap_or_default()
            .replace("\r\n", "\n")
            .replace('\r', "\n");
        if out.to.len() + out.cc.len() + out.bcc.len() > limits.max_recipients {
            return Err(Error::limit(Limit::Recipients));
        }
        Ok(out)
    }
}

/// A subject's line breaks, and any other control character, as spaces; a CRLF is one space.
fn one_line(text: &str) -> String {
    text.replace("\r\n", " ")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// A comma-separated, percent-encoded list of addr-specs, keeping only the plausible ones.
fn recipients(encoded: &str) -> Vec<String> {
    encoded
        .split(',')
        .map(percent_decode)
        .filter_map(|email| {
            let email = email.trim();
            plausible(email).then(|| email.to_owned())
        })
        .collect()
}

/// `local@domain`, both halves non-empty, nothing that would let it become a second header or
/// a second recipient once it is written into a message.
///
/// This is the injection check and nothing more: it does not judge whether the address is
/// deliverable, and a caller that writes it into a header still escapes it as its writer needs.
fn plausible(email: &str) -> bool {
    let Some((local, domain)) = email.rsplit_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && !email
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | ',' | ';'))
}

/// `%XX` decoded as UTF-8, with anything undecodable replaced rather than refused.
///
/// Not `application/x-www-form-urlencoded`: RFC 6068 gives `+` no meaning, so it stays a `+`,
/// which matters in the local part of an address.
fn percent_decode(text: &str) -> String {
    percent_encoding::percent_decode_str(text)
        .decode_utf8_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to(emails: &[&str]) -> Vec<String> {
        emails.iter().map(|email| (*email).to_owned()).collect()
    }

    struct Case {
        uri: &'static str,
        to: &'static [&'static str],
        cc: &'static [&'static str],
        bcc: &'static [&'static str],
        subject: &'static str,
        body: &'static str,
    }

    const NONE: &[&str] = &[];

    /// RFC 6068 §6.1 and §6.2's examples, with the example addresses they use, and the edges
    /// around them.
    const CASES: &[Case] = &[
        Case {
            uri: "mailto:chris@example.com",
            to: &["chris@example.com"],
            cc: NONE,
            bcc: NONE,
            subject: "",
            body: "",
        },
        Case {
            uri: "mailto:infobot@example.com?subject=current-issue",
            to: &["infobot@example.com"],
            cc: NONE,
            bcc: NONE,
            subject: "current-issue",
            body: "",
        },
        Case {
            uri: "mailto:infobot@example.com?body=send%20current-issue%0D%0Asend%20index",
            to: &["infobot@example.com"],
            cc: NONE,
            bcc: NONE,
            subject: "",
            body: "send current-issue\nsend index",
        },
        Case {
            uri: "mailto:joe@example.com?cc=bob@example.com&body=hello",
            to: &["joe@example.com"],
            cc: &["bob@example.com"],
            bcc: NONE,
            subject: "",
            body: "hello",
        },
        Case {
            uri: "mailto:?to=joe@example.com&cc=bob@example.com&body=hello",
            to: &["joe@example.com"],
            cc: &["bob@example.com"],
            bcc: NONE,
            subject: "",
            body: "hello",
        },
        Case {
            uri: "mailto:addr1@an.example,addr2@an.example",
            to: &["addr1@an.example", "addr2@an.example"],
            cc: NONE,
            bcc: NONE,
            subject: "",
            body: "",
        },
        Case {
            uri: "mailto:?to=addr1@an.example,addr2@an.example",
            to: &["addr1@an.example", "addr2@an.example"],
            cc: NONE,
            bcc: NONE,
            subject: "",
            body: "",
        },
        Case {
            uri: "mailto:addr1@an.example?to=addr2@an.example&bcc=hidden@an.example",
            to: &["addr1@an.example", "addr2@an.example"],
            cc: NONE,
            bcc: &["hidden@an.example"],
            subject: "",
            body: "",
        },
        // `%25` is a literal percent, and `+` stays a `+` (RFC 6068 §2, §6.1).
        Case {
            uri: "mailto:%22not%40me%22@example.org",
            to: &["\"not@me\"@example.org"],
            cc: NONE,
            bcc: NONE,
            subject: "",
            body: "",
        },
        Case {
            uri: "mailto:user+mailto@example.org?subject=100%25+sure",
            to: &["user+mailto@example.org"],
            cc: NONE,
            bcc: NONE,
            subject: "100%+sure",
            body: "",
        },
        // Scheme and field names in any case; UTF-8 in percent escapes.
        Case {
            uri: "MAILTO:user@example.org?SUBJECT=caf%C3%A9&Body=%E2%98%95",
            to: &["user@example.org"],
            cc: NONE,
            bcc: NONE,
            subject: "café",
            body: "☕",
        },
        // A link that names nobody is still a composer to open.
        Case {
            uri: "mailto:?subject=hello",
            to: NONE,
            cc: NONE,
            bcc: NONE,
            subject: "hello",
            body: "",
        },
        Case {
            uri: "mailto:",
            to: NONE,
            cc: NONE,
            bcc: NONE,
            subject: "",
            body: "",
        },
        // A second subject does not replace the first; a line break in a subject cannot start
        // a header of its own.
        Case {
            uri: "mailto:a@example.org?subject=one%0D%0ABcc:%20x@example.org&subject=two",
            to: &["a@example.org"],
            cc: NONE,
            bcc: NONE,
            subject: "one Bcc: x@example.org",
            body: "",
        },
        // Fields a link may not set are dropped, and so is a fragment.
        Case {
            uri: "mailto:a@example.org?in-reply-to=%3C1@x%3E&from=boss@example.org&attach=/etc/passwd#frag",
            to: &["a@example.org"],
            cc: NONE,
            bcc: NONE,
            subject: "",
            body: "",
        },
        // An address that could smuggle a second one, or is not an address, is dropped.
        Case {
            uri: "mailto:a@example.org%0D%0ABcc:b@example.org,not-an-address,%3Cc@example.org%3E",
            to: NONE,
            cc: NONE,
            bcc: NONE,
            subject: "",
            body: "",
        },
    ];

    #[test]
    fn a_mailto_uri_reads_as_the_message_it_asks_for() {
        for case in CASES {
            let got = case
                .uri
                .parse::<MailtoUri>()
                .unwrap_or_else(|_| panic!("{}: refused", case.uri));
            let want = MailtoUri {
                to: to(case.to),
                cc: to(case.cc),
                bcc: to(case.bcc),
                subject: case.subject.to_owned(),
                body: case.body.to_owned(),
            };
            assert_eq!(got, want, "case {}", case.uri);
        }
    }

    #[test]
    fn a_link_past_a_limit_is_refused_not_truncated() {
        let long = format!("mailto:a@example.org?body={}", "x".repeat(20_000));
        assert_eq!(
            long.parse::<MailtoUri>().unwrap_err().kind(),
            &ErrorKind::LimitExceeded(Limit::Uri)
        );
        let many = format!("mailto:{}", vec!["a@example.org"; 101].join(","));
        assert_eq!(
            many.parse::<MailtoUri>().unwrap_err().kind(),
            &ErrorKind::LimitExceeded(Limit::Recipients)
        );
        let fits = format!("mailto:{}", vec!["a@example.org"; 100].join(","));
        assert_eq!(fits.parse::<MailtoUri>().unwrap().to.len(), 100);
    }

    #[test]
    fn only_the_mailto_scheme_is_read() {
        for uri in [
            "https://example.org/",
            "mail:to@example.org",
            "a@example.org",
            "",
        ] {
            assert_eq!(
                uri.parse::<MailtoUri>().unwrap_err().kind(),
                &ErrorKind::NotMailto,
                "case {uri:?}"
            );
        }
    }

    #[test]
    fn percent_decoding_leaves_plus_and_broken_escapes_alone() {
        const CASES: &[(&str, &str)] = &[
            ("a%20b", "a b"),
            ("a+b", "a+b"),
            ("100%", "100%"),
            ("%zz", "%zz"),
            ("caf%C3%A9", "café"),
            ("%0D%0A", "\r\n"),
        ];
        for (input, expected) in CASES {
            assert_eq!(percent_decode(input), *expected, "case {input:?}");
        }
    }
}
