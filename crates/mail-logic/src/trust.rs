//! What a name or a link claims, against where it really goes.
//!
//! Two checks, both on the **registered domain**: the part of a host someone registered, one
//! label under its public suffix. `mail.example.co.uk` is registered as `example.co.uk`, not
//! `co.uk`, which is why this reads the Public Suffix List (through `psl`) instead of taking
//! the last two labels — the naive rule would call every British sender the same one.
//!
//! Domains are tokens, compared whole, never as substrings: a brand's
//! domain matches only when the registered domains are equal, so `evil-paypal.com` and
//! `paypal.com.evil.example` are both somebody else.

mod links;
pub mod warnings;
mod words;

pub use links::{Link, links_of};

/// The registered domain of `host`, lower-cased. `None` for an IP literal, a bare suffix, or a
/// name that is not ASCII (a Unicode host arrives here already in its `xn--` form or not at all).
pub fn registered(host: &str) -> Option<String> {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || !host.is_ascii() || host.parse::<std::net::IpAddr>().is_ok() {
        return None;
    }
    if host.split('.').any(|label| label.is_empty()) {
        return None;
    }
    psl::domain_str(&host).map(str::to_owned)
}

/// Whether `host` ends in a suffix the list actually knows. `note.txt` is not a domain.
fn known_suffix(host: &str) -> bool {
    psl::suffix(host.as_bytes()).is_some_and(|suffix| suffix.is_known())
}

/// The display name names a brand, and the address is not one of theirs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spoof {
    /// The brand as it is written: "Google".
    pub brand: &'static str,
    /// Where the mail really came from: the address's registered domain, or its whole domain
    /// when it has none.
    pub domain: String,
}

/// Check a sender. `None` when the name names no brand, or when it does and the address is
/// really theirs, subdomains included.
pub fn spoof(display: Option<&str>, email: &str) -> Option<Spoof> {
    let name = display?;
    let words: Vec<String> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    // The names phishing borrows, and the domains really theirs, are `providers.toml`'s: small,
    // fixed and public, because a list that grew to guess at every company would turn the flag
    // into noise.
    let brand = mail_domain::providers::brands()
        .iter()
        .find(|brand| words.contains(&brand.word))?;
    let host = email.rsplit_once('@').map_or("", |(_, host)| host);
    let theirs = registered(host);
    let genuine = theirs
        .as_deref()
        .is_some_and(|domain| brand.domains.iter().any(|d| d == domain));
    (!genuine).then(|| Spoof {
        brand: brand.name.as_str(),
        domain: theirs.unwrap_or_else(|| host.to_ascii_lowercase()),
    })
}

/// Where a link goes, as the pill shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    /// `https://` + `sub.` + **registered** + path.
    Web {
        scheme: String,
        sub: String,
        registered: String,
        path: String,
    },
    /// The link's text names one registered domain and the link goes to another.
    Lies { goes_to: String, claims: String },
    /// Not a web address with a registered domain: `mailto:`, an IP, a bare suffix.
    Other(String),
}

/// Read a link: its target, and whether its visible text names somewhere else.
pub fn destination(text: &str, href: &str) -> Destination {
    let Some((scheme, host, path)) = split_url(href) else {
        return Destination::Other(href.to_owned());
    };
    let Some(reg) = registered(&host) else {
        return Destination::Other(href.to_owned());
    };
    if let Some(claims) = named_domain(text) {
        // A link wrapped by Microsoft's Safe Links is judged by the address it wraps.
        let goes_to = wrapped(&host, href).unwrap_or_else(|| reg.clone());
        if claims != goes_to && !one_brand(&claims, &goes_to) {
            return Destination::Lies { goes_to, claims };
        }
    }
    let sub = host[..host.len() - reg.len()].to_owned();
    Destination::Web {
        scheme: format!("{scheme}://"),
        sub,
        registered: reg,
        path,
    }
}

/// The registered domain a Safe Links address wraps, from its `url` parameter.
fn wrapped(host: &str, href: &str) -> Option<String> {
    host.strip_suffix(".safelinks.protection.outlook.com")?;
    // An address that does not parse wraps nothing, and is judged as it stands.
    let outer = url::Url::parse(href).ok()?;
    let (_, inner) = outer.query_pairs().find(|(name, _)| name == "url")?;
    let (_, host, _) = split_url(&inner)?;
    registered(&host)
}

/// Whether both domains are one brand's (`providers.toml`): `google.com` and `youtube.com`.
fn one_brand(a: &str, b: &str) -> bool {
    mail_domain::providers::brands()
        .iter()
        .any(|brand| brand.domains.iter().any(|d| d == a) && brand.domains.iter().any(|d| d == b))
}

/// `(scheme, host, path)` of an `http` or `https` URL. The host is lower-cased, and the
/// userinfo is dropped: in `https://paypal.com@evil.example/` the host is `evil.example`.
fn split_url(href: &str) -> Option<(String, String, String)> {
    let (scheme, rest) = href.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = match host.strip_prefix('[') {
        // An IPv6 literal has no registered domain; say so by returning its text.
        Some(_) => host,
        None => host.split(':').next().unwrap_or(host),
    };
    let path = path.split(['?', '#']).next().unwrap_or("").to_owned();
    Some((scheme, host.to_ascii_lowercase(), path))
}

/// The registered domain the text of a link names, if it names one.
///
/// A word that looks like a host — labels and dots, ending in a suffix the list knows — after
/// any scheme and before any path. "Click here" names none; "g00gle.com/verify" names
/// `g00gle.com`.
fn named_domain(text: &str) -> Option<String> {
    text.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '(' | ')' | ','))
        .filter_map(|word| {
            let word = word.trim_matches(|c: char| matches!(c, '.' | ':' | ';' | '!' | '?'));
            // Written as an address, it is one whatever it ends in.
            let written = word.contains("://") || word.starts_with("www.");
            let word = word
                .split_once("://")
                .map_or(word, |(_, rest)| rest)
                .split(['/', '?', '#'])
                .next()
                .unwrap_or("");
            let word = word.rsplit_once('@').map_or(word, |(_, host)| host);
            let looks = word.contains('.')
                && word
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
            let file = !written
                && word
                    .rsplit_once('.')
                    .is_some_and(|(_, end)| words::words().file_suffixes.iter().any(|s| s == end));
            (looks && !file && known_suffix(&word.to_ascii_lowercase()))
                .then(|| registered(word))
                .flatten()
        })
        .next()
}

#[cfg(test)]
mod tests;
