//! The two DNS records a brand logo rests on: the BIMI assertion record and the DMARC policy
//! record, read from their TXT strings, and whether a message may show a logo at all.
//!
//! BIMI's assertion record (draft-brand-indicators-for-message-identification, "BIMI Assertion
//! Record Definition") is a tag list like DKIM's: `v=BIMI1; l=<https URL of an SVG>; a=<https
//! URL of the evidence document>`. `v` must come first and be exactly `BIMI1`; tags this reader
//! does not know are ignored. DMARC's (RFC 7489 §6.3) is the same shape, `v=DMARC1; p=reject;
//! sp=…; pct=…`.

use crate::{Error, ErrorKind};
use email_headers::HttpsUrl;

/// The longest TXT string read, in bytes. A BIMI or DMARC record is a short tag list; a DNS TXT
/// answer is at most 64 KiB, and anything past this is refused unread.
pub const MAX_RECORD_LEN: usize = 4096;

/// The most TXT strings [`BimiRecord::select`] and [`DmarcRecord::select`] look at. A name with
/// more is read as having no record: the draft has several records mean none.
pub const MAX_RECORDS: usize = 64;

/// A domain's BIMI assertion record.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct BimiRecord {
    /// Where the logo is: an `https:` URL. `None` when `l=` is empty or absent.
    pub location: Option<HttpsUrl>,
    /// Where the evidence document (a Verified Mark Certificate) is: an `https:` URL. `None`
    /// when `a=` is empty or absent, which is a self-asserted logo that nobody vouched for.
    pub evidence: Option<HttpsUrl>,
}

impl std::str::FromStr for BimiRecord {
    type Err = Error;

    /// One TXT string, as a BIMI record: the draft's grammar, with `v=BIMI1` first, tag names in
    /// any case, unknown tags ignored, and `l` and `a` each at most once and each empty or one
    /// `https:` URL without credentials.
    fn from_str(txt: &str) -> Result<BimiRecord, Error> {
        let tags = tag_list(txt)?.ok_or_else(|| Error::new(ErrorKind::NotBimi))?;
        match tags.first() {
            Some((name, value)) if name == "v" && value == "BIMI1" => {}
            _ => return Err(Error::new(ErrorKind::NotBimi)),
        }
        let mut location = None;
        let mut evidence = None;
        for (name, value) in tags.iter().skip(1) {
            let slot = match name.as_str() {
                "l" => &mut location,
                "a" => &mut evidence,
                "v" => return Err(Error::new(ErrorKind::Repeated(name.clone()))),
                _ => continue,
            };
            if slot.is_some() {
                return Err(Error::new(ErrorKind::Repeated(name.clone())));
            }
            *slot = Some(https_or_empty(value)?);
        }
        Ok(BimiRecord {
            location: location.flatten(),
            evidence: evidence.flatten(),
        })
    }
}

impl BimiRecord {
    /// The one BIMI record among the TXT strings found at a name. `None` when none of them opens
    /// with `v=BIMI1`, and when more than one does: the draft has a receiver treat several
    /// records as none, since which one the domain meant cannot be known.
    #[must_use]
    pub fn select(txts: &[String]) -> Option<Result<BimiRecord, Error>> {
        if txts.len() > MAX_RECORDS {
            return None;
        }
        let mut candidates = txts.iter().filter(
            |txt| !matches!(txt.parse::<BimiRecord>(), Err(e) if e.kind() == &ErrorKind::NotBimi),
        );
        let first = candidates.next()?;
        if candidates.next().is_some() {
            return None;
        }
        Some(first.parse())
    }
}

/// `value` as `Some(url)`, `None` when empty, or an error when it is anything but one `https:`
/// URL. A comma-separated list (an older draft allowed two) is refused rather than guessed at.
fn https_or_empty(value: &str) -> Result<Option<HttpsUrl>, Error> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let bad = || Error::new(ErrorKind::NotHttps(value.to_owned()));
    if value.contains(',') || value.chars().any(char::is_whitespace) {
        return Err(bad());
    }
    // One `HttpsUrl` for the unsubscribe link and the logo: https, a host, and no credentials.
    value.parse::<HttpsUrl>().map(Some).map_err(|_| bad())
}

/// `name=value; name=value`, names lower case and values trimmed. `Ok(None)` when a part has no
/// `=`, or a name is empty; an error when the text is past [`MAX_RECORD_LEN`].
fn tag_list(txt: &str) -> Result<Option<Vec<(String, String)>>, Error> {
    if txt.len() > MAX_RECORD_LEN {
        return Err(Error::new(ErrorKind::TooLong));
    }
    Ok(txt
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (name, value) = part.split_once('=')?;
            let name = name.trim().to_ascii_lowercase();
            (!name.is_empty()).then(|| (name, value.trim().to_owned()))
        })
        .collect())
}

/// What a DMARC record asks receivers to do with mail that fails (RFC 7489 §6.3 `p` and `sp`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DmarcPolicy {
    /// `none`: no action.
    None,
    /// `quarantine`: treat with suspicion.
    Quarantine,
    /// `reject`: refuse.
    Reject,
}

/// A domain's DMARC policy record: the parts BIMI reads.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DmarcRecord {
    /// `p`: the domain's own policy.
    pub policy: DmarcPolicy,
    /// `sp`: its subdomains', when it states one.
    pub subdomain_policy: Option<DmarcPolicy>,
    /// `pct`: the share of failing mail the policy applies to, 0 to 100; 100 when absent.
    pub percent: u8,
}

impl std::str::FromStr for DmarcRecord {
    type Err = Error;

    /// One TXT string, as a DMARC record. An error when it is not one (`NotDmarc`), or its `p`
    /// is missing or not a word DMARC defines (§6.6.3 would read a missing `p` as `none` in some
    /// cases; as far as a logo is concerned that is the same answer).
    fn from_str(txt: &str) -> Result<DmarcRecord, Error> {
        let not = || Error::new(ErrorKind::NotDmarc);
        let tags = tag_list(txt)?.ok_or_else(not)?;
        match tags.first() {
            Some((name, value)) if name == "v" && value == "DMARC1" => {}
            _ => return Err(not()),
        }
        let find = |tag: &str| {
            tags.iter()
                .find(|(name, _)| name == tag)
                .map(|(_, value)| value.as_str())
        };
        let policy_of = |word: &str| match word.to_ascii_lowercase().as_str() {
            "none" => Some(DmarcPolicy::None),
            "quarantine" => Some(DmarcPolicy::Quarantine),
            "reject" => Some(DmarcPolicy::Reject),
            _ => None,
        };
        let policy = find("p").and_then(policy_of).ok_or_else(not)?;
        let subdomain_policy = match find("sp") {
            Some(word) => Some(policy_of(word).ok_or_else(not)?),
            None => None,
        };
        let percent = match find("pct") {
            Some(n) => n.parse::<u8>().ok().filter(|n| *n <= 100).ok_or_else(not)?,
            None => 100,
        };
        Ok(DmarcRecord {
            policy,
            subdomain_policy,
            percent,
        })
    }
}

impl DmarcRecord {
    /// The DMARC record among the TXT strings at `_dmarc.<domain>`: exactly one (RFC 7489
    /// §6.6.3 has a receiver use no policy when there are several).
    #[must_use]
    pub fn select(txts: &[String]) -> Option<DmarcRecord> {
        if txts.len() > MAX_RECORDS {
            return None;
        }
        let mut found = txts
            .iter()
            .filter_map(|txt| txt.parse::<DmarcRecord>().ok());
        let one = found.next()?;
        found.next().is_none().then_some(one)
    }
}

/// Whether the DMARC policy that governs the author domain is at enforcement, as BIMI requires
/// before any logo is shown: `quarantine` applied to all mail, or `reject`.
///
/// `author` is the record at `_dmarc.<author domain>`, `organisational` the one at the
/// organisational domain's (the same record when the author domain is the organisational
/// domain). The author's own record governs when there is one; otherwise the organisational
/// domain's subdomain policy, else its policy. The organisational domain's own `p` must not be
/// `none` either, nor its `sp` when the author is a subdomain.
pub fn enforced(
    author: Option<&DmarcRecord>,
    organisational: Option<&DmarcRecord>,
    author_is_organisational: bool,
) -> bool {
    let strict = |policy: DmarcPolicy, percent: u8| match policy {
        DmarcPolicy::Reject => true,
        DmarcPolicy::Quarantine => percent == 100,
        DmarcPolicy::None => false,
    };
    let governing = match (author, organisational) {
        (Some(own), _) => strict(own.policy, own.percent),
        (None, Some(org)) if !author_is_organisational => {
            strict(org.subdomain_policy.unwrap_or(org.policy), org.percent)
        }
        _ => false,
    };
    let org_ok = match organisational {
        Some(org) => {
            org.policy != DmarcPolicy::None
                && (author_is_organisational || org.subdomain_policy != Some(DmarcPolicy::None))
        }
        None => author_is_organisational,
    };
    governing && org_ok
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> HttpsUrl {
        text.parse().unwrap()
    }

    fn record(l: Option<&str>, a: Option<&str>) -> Result<BimiRecord, Error> {
        Ok(BimiRecord {
            location: l.map(url),
            evidence: a.map(url),
        })
    }

    fn err(kind: ErrorKind) -> Result<BimiRecord, Error> {
        Err(Error::from(kind))
    }

    #[test]
    fn a_bimi_record_is_read_by_the_drafts_grammar() {
        let svg = "https://brand.example/logo.svg";
        let pem = "https://brand.example/vmc.pem";
        let cases: &[(&str, &str, Result<BimiRecord, Error>)] = &[
            (
                "both",
                "v=BIMI1; l=https://brand.example/logo.svg; a=https://brand.example/vmc.pem",
                record(Some(svg), Some(pem)),
            ),
            (
                "no evidence",
                "v=BIMI1; l=https://brand.example/logo.svg",
                record(Some(svg), None),
            ),
            (
                "empty evidence",
                "v=BIMI1; l=https://brand.example/logo.svg; a=;",
                record(Some(svg), None),
            ),
            ("declined", "v=BIMI1; l=; a=;", record(None, None)),
            (
                "spaces and an unknown tag",
                "  v = BIMI1 ;  x=whatever;l = https://brand.example/logo.svg ; ",
                record(Some(svg), None),
            ),
            (
                "tag names are any case",
                "v=BIMI1; L=https://brand.example/logo.svg; A=https://brand.example/vmc.pem",
                record(Some(svg), Some(pem)),
            ),
            (
                "not first",
                "l=https://brand.example/logo.svg; v=BIMI1",
                err(ErrorKind::NotBimi),
            ),
            (
                "another version",
                "v=BIMI2; l=https://brand.example/logo.svg",
                err(ErrorKind::NotBimi),
            ),
            (
                "lower-case version",
                "v=bimi1; l=https://brand.example/logo.svg",
                err(ErrorKind::NotBimi),
            ),
            (
                "spf",
                "v=spf1 include:_spf.example -all",
                err(ErrorKind::NotBimi),
            ),
            (
                "plain http",
                "v=BIMI1; l=http://brand.example/logo.svg",
                err(ErrorKind::NotHttps(
                    "http://brand.example/logo.svg".to_owned(),
                )),
            ),
            (
                "two locations",
                "v=BIMI1; l=https://a.example/1.svg,https://b.example/2.svg",
                err(ErrorKind::NotHttps(
                    "https://a.example/1.svg,https://b.example/2.svg".to_owned(),
                )),
            ),
            (
                "a data url",
                "v=BIMI1; l=data:image/svg+xml,<svg/>",
                err(ErrorKind::NotHttps("data:image/svg+xml,<svg/>".to_owned())),
            ),
            (
                "repeated",
                "v=BIMI1; l=https://brand.example/logo.svg; l=https://brand.example/logo.svg",
                err(ErrorKind::Repeated("l".to_owned())),
            ),
            ("no equals", "v=BIMI1; garbage", err(ErrorKind::NotBimi)),
        ];
        for (name, txt, want) in cases {
            assert_eq!(&txt.parse::<BimiRecord>(), want, "case: {name}");
        }
    }

    #[test]
    fn several_records_are_none() {
        let one = "v=BIMI1; l=https://brand.example/logo.svg".to_owned();
        let spf = "v=spf1 -all".to_owned();
        assert_eq!(
            BimiRecord::select(&[spf.clone(), one.clone()]),
            Some(record(Some("https://brand.example/logo.svg"), None))
        );
        assert_eq!(BimiRecord::select(&[one.clone(), one]), None);
        assert_eq!(BimiRecord::select(&[spf]), None);
        assert_eq!(BimiRecord::select(&[]), None);
    }

    fn dmarc(p: DmarcPolicy, sp: Option<DmarcPolicy>, pct: u8) -> DmarcRecord {
        DmarcRecord {
            policy: p,
            subdomain_policy: sp,
            percent: pct,
        }
    }

    #[test]
    fn a_dmarc_record_is_read_for_its_policy() {
        use DmarcPolicy as D;
        let cases: &[(&str, Option<DmarcRecord>)] = &[
            ("v=DMARC1; p=reject", Some(dmarc(D::Reject, None, 100))),
            (
                "v=DMARC1; p=quarantine; sp=none; pct=50; rua=mailto:d@example.com",
                Some(dmarc(D::Quarantine, Some(D::None), 50)),
            ),
            ("v=DMARC1;p=NONE", Some(dmarc(D::None, None, 100))),
            ("v=DMARC1; rua=mailto:d@example.com", None),
            ("v=DMARC1; p=bounce", None),
            ("v=DMARC1; p=reject; pct=101", None),
            ("v=DMARC1; p=reject; sp=maybe", None),
            ("p=reject; v=DMARC1", None),
            ("v=spf1 -all", None),
        ];
        for (txt, want) in cases {
            assert_eq!(&txt.parse::<DmarcRecord>().ok(), want, "{txt}");
        }
        let two = [
            "v=DMARC1; p=reject".to_owned(),
            "v=DMARC1; p=none".to_owned(),
        ];
        assert_eq!(DmarcRecord::select(&two), None, "two records are none");
    }

    #[test]
    fn only_a_policy_at_enforcement_allows_a_logo() {
        use DmarcPolicy as D;
        let reject = dmarc(D::Reject, None, 100);
        let quarantine = dmarc(D::Quarantine, None, 100);
        let partial = dmarc(D::Quarantine, None, 50);
        let none = dmarc(D::None, None, 100);
        let loose_subs = dmarc(D::Reject, Some(D::None), 100);
        let strict_subs = dmarc(D::None, Some(D::Reject), 100);
        // (case, the author's record, the organisational domain's, the same domain, allowed)
        type Case<'a> = (
            &'a str,
            Option<&'a DmarcRecord>,
            Option<&'a DmarcRecord>,
            bool,
            bool,
        );
        let cases: &[Case] = &[
            ("org reject", Some(&reject), Some(&reject), true, true),
            (
                "org quarantine",
                Some(&quarantine),
                Some(&quarantine),
                true,
                true,
            ),
            (
                "org quarantine at half",
                Some(&partial),
                Some(&partial),
                true,
                false,
            ),
            ("org none", Some(&none), Some(&none), true, false),
            ("no record", None, None, true, false),
            ("sub under org reject", None, Some(&reject), false, true),
            (
                "sub under org sp=none",
                None,
                Some(&loose_subs),
                false,
                false,
            ),
            (
                "sub under org p=none sp=reject",
                None,
                Some(&strict_subs),
                false,
                false,
            ),
            (
                "sub with its own reject",
                Some(&reject),
                Some(&reject),
                false,
                true,
            ),
            (
                "sub with its own none",
                Some(&none),
                Some(&reject),
                false,
                false,
            ),
            ("sub with no org record", Some(&reject), None, false, false),
        ];
        for (name, author, org, same, want) in cases {
            assert_eq!(enforced(*author, *org, *same), *want, "case: {name}");
        }
    }

    #[test]
    fn a_url_with_credentials_is_not_a_logo_location() {
        let txt = "v=BIMI1; l=https://user:pw@brand.example/logo.svg";
        assert!(matches!(
            txt.parse::<BimiRecord>().unwrap_err().kind(),
            ErrorKind::NotHttps(_)
        ));
    }

    #[test]
    fn a_record_past_the_length_limit_is_refused_unread() {
        let txt = format!(
            "v=BIMI1; l=https://brand.example/{}",
            "a".repeat(MAX_RECORD_LEN)
        );
        assert_eq!(
            txt.parse::<BimiRecord>().unwrap_err().kind(),
            &ErrorKind::TooLong
        );
        let dmarc = format!("v=DMARC1; p=reject; rua={}", "a".repeat(MAX_RECORD_LEN));
        assert_eq!(
            dmarc.parse::<DmarcRecord>().unwrap_err().kind(),
            &ErrorKind::TooLong
        );
    }

    #[test]
    fn a_name_with_too_many_records_has_none() {
        let one = "v=BIMI1; l=https://brand.example/logo.svg".to_owned();
        let spf = "v=spf1 -all".to_owned();
        let mut many = vec![spf; MAX_RECORDS];
        many.push(one);
        assert_eq!(BimiRecord::select(&many), None);
    }
}
