//! A value too long for one keyring entry, kept in several.
//!
//! The Windows Credential Manager holds at most 2560 bytes in an entry, 1280 UTF-16 code units
//! as a password. A Microsoft sign-in's tokens and an S/MIME key are longer. A value over the
//! limit is cut into parts, each in an entry of its own named `<user>#1`, `<user>#2` and so on,
//! and the entry `<user>` holds only a head: the marker and the number of parts (`mailo-parts:3`).
//! A value that fits is the entry itself, as any keyring would hold it, so a keyring with no
//! limit holds what it always held.
//!
//! Formats frozen by every earlier build, read and written alike:
//!
//! - a head is the marker followed by a count from 2 to [`MOST_PARTS`];
//! - a value that begins with the marker is kept in parts all the same, so it is never taken
//!   for a head;
//! - a write that fails part-way removes what it wrote, and the entry it was replacing when that
//!   was in parts, so a read never joins two values.

use keyring_core::{CredentialStore, Entry, Error, Result};

/// How many parts one value may be cut into. More in a head is a damaged head.
pub(super) const MOST_PARTS: usize = 64;

/// What is wrong with a value in parts.
#[derive(Debug, thiserror::Error)]
enum Damage {
    #[error("part {index} of {count} is missing")]
    MissingPart { index: usize, count: usize },
    #[error("its head names no number of parts from 2 to {MOST_PARTS}")]
    Head,
}

fn damaged(why: Damage) -> Error {
    Error::BadDataFormat(Vec::new(), Box::new(why))
}

fn entry(store: &CredentialStore, service: &str, user: &str) -> Result<Entry> {
    store.build(service, user, None)
}

fn part(user: &str, index: usize) -> String {
    format!("{user}#{index}")
}

fn get(store: &CredentialStore, service: &str, user: &str) -> Result<Option<String>> {
    match entry(store, service, user)?.get_password() {
        Ok(value) => Ok(Some(value)),
        Err(Error::NoEntry) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Whether `user` was there to remove.
fn delete(store: &CredentialStore, service: &str, user: &str) -> Result<bool> {
    match entry(store, service, user)?.delete_credential() {
        Ok(()) => Ok(true),
        Err(Error::NoEntry) => Ok(false),
        Err(e) => Err(e),
    }
}

/// The number of parts a head names, or `None` when `text` is no head.
fn count(marker: &str, text: &str) -> Result<Option<usize>> {
    let Some(rest) = text.strip_prefix(marker) else {
        return Ok(None);
    };
    match rest.parse::<usize>() {
        Ok(count) if (2..=MOST_PARTS).contains(&count) => Ok(Some(count)),
        _ => Err(damaged(Damage::Head)),
    }
}

/// `value` cut so that every piece fits `limit` UTF-16 code units, never inside a character.
fn cut(value: &str, limit: Option<usize>) -> Vec<&str> {
    let Some(most) = limit else {
        return vec![value];
    };
    // A character is at most two units, so a limit under two could never place one.
    let most = most.max(2);
    let mut pieces = Vec::new();
    let (mut start, mut units) = (0, 0);
    for (at, c) in value.char_indices() {
        if units + c.len_utf16() > most {
            pieces.push(&value[start..at]);
            start = at;
            units = 0;
        }
        units += c.len_utf16();
    }
    pieces.push(&value[start..]);
    pieces
}

/// The value in `user`, whole, or `None` when there is no such entry.
pub(super) fn read(
    store: &CredentialStore,
    service: &str,
    user: &str,
    marker: &str,
) -> Result<Option<String>> {
    let Some(head) = get(store, service, user)? else {
        return Ok(None);
    };
    let Some(parts) = count(marker, &head)? else {
        return Ok(Some(head));
    };
    let mut value = String::new();
    for index in 1..=parts {
        match get(store, service, &part(user, index))? {
            Some(piece) => value.push_str(&piece),
            None => {
                return Err(damaged(Damage::MissingPart {
                    index,
                    count: parts,
                }));
            }
        }
    }
    Ok(Some(value))
}

/// Keeps `value` in `user`, replacing what was there, cut to `limit` UTF-16 code units a part.
pub(super) fn write(
    store: &CredentialStore,
    service: &str,
    user: &str,
    marker: &str,
    limit: Option<usize>,
    value: &str,
) -> Result<()> {
    // A damaged head names no count; the sweep after the write still finds its parts.
    let head = get(store, service, user)?;
    let was_in_parts = head.as_deref().is_some_and(|head| head.starts_with(marker));
    let before = head
        .and_then(|head| count(marker, &head).ok().flatten()) // a damaged head: see above
        .unwrap_or(0);
    let mut pieces = cut(value, limit);
    if pieces.len() == 1 && value.starts_with(marker) {
        pieces.push("");
    }
    if pieces.len() > MOST_PARTS {
        let most = limit.map_or(usize::MAX, |units| units.saturating_mul(MOST_PARTS));
        return Err(Error::TooLong(
            user.to_owned(),
            u32::try_from(most).unwrap_or(u32::MAX),
        ));
    }
    let now = if let [whole] = pieces.as_slice() {
        entry(store, service, user)?.set_password(whole)?;
        0
    } else {
        for (at, piece) in pieces.iter().enumerate() {
            let put = entry(store, service, &part(user, at + 1))
                .and_then(|entry| entry.set_password(piece));
            if let Err(e) = put {
                undo(store, service, user, before, at);
                return Err(e);
            }
        }
        let head = format!("{marker}{}", pieces.len());
        if let Err(e) = entry(store, service, user).and_then(|entry| entry.set_password(&head)) {
            undo(store, service, user, before, pieces.len());
            return Err(e);
        }
        pieces.len()
    };
    // A whole value over a whole value leaves no parts to look for: no delete is asked of the
    // keyring, which a locked one would refuse.
    if now == 0 && !was_in_parts {
        return Ok(());
    }
    sweep(store, service, user, now + 1, before)
}

/// Takes back a write that failed after `written` parts: the head too, when the value it was
/// replacing was in parts and some of them are overwritten.
fn undo(store: &CredentialStore, service: &str, user: &str, before: usize, written: usize) {
    if written == 0 {
        return;
    }
    // Best effort: the write's own error is what the caller is told, and a part left behind is
    // found by the next write's sweep.
    if before > 0 {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "best effort: the write's own error is what the caller is told, and a part left behind is found by the next write's sweep"
        )]
        let _ = delete(store, service, user); // see above
    }
    #[expect(
        clippy::let_underscore_must_use,
        reason = "best effort: the write's own error is what the caller is told, and a part left behind is found by the next write's sweep"
    )]
    let _ = sweep(store, service, user, 1, written.max(before)); // see above
}

/// Removes the parts from `from` on: through `through`, and past it while there are more.
fn sweep(
    store: &CredentialStore,
    service: &str,
    user: &str,
    from: usize,
    through: usize,
) -> Result<()> {
    let mut index = from;
    loop {
        let was = delete(store, service, &part(user, index))?;
        if !was && index > through {
            return Ok(());
        }
        if index >= MOST_PARTS && index >= through {
            return Ok(());
        }
        index += 1;
    }
}

/// Removes `user` and every part of it. An entry that is not there is already removed.
pub(super) fn remove(
    store: &CredentialStore,
    service: &str,
    user: &str,
    marker: &str,
) -> Result<()> {
    // A damaged head still has to go, with the parts it may have had; one that does not read
    // leaves the sweep to find them.
    let parts = match get(store, service, user) {
        Ok(Some(head)) => count(marker, &head).map_or(MOST_PARTS, |parts| parts.unwrap_or(0)),
        Ok(None) | Err(_) => 0,
    };
    sweep(store, service, user, 1, parts)?;
    delete(store, service, user).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use keyring_core::mock::Store;

    const MARKER: &str = "test-parts:";

    #[test]
    fn a_value_is_cut_where_it_fits_and_never_inside_a_character() {
        let cases: &[(&str, Option<usize>, &[&str])] = &[
            ("{\"a\":1}", None, &["{\"a\":1}"]),
            ("{\"a\":1}", Some(8), &["{\"a\":1}"]),
            ("0123456789", Some(8), &["01234567", "89"]),
            // Each of these is two UTF-16 units, as it is to Windows.
            ("😀😀😀😀😀", Some(8), &["😀😀😀😀", "😀"]),
            ("1234567😀", Some(8), &["1234567", "😀"]),
            ("", Some(8), &[""]),
        ];
        for (value, limit, expect) in cases {
            assert_eq!(cut(value, *limit), *expect, "{value:?} at {limit:?}");
        }
    }

    #[test]
    fn a_long_value_is_a_head_and_parts_and_comes_back_whole() {
        let store = Store::new().unwrap();
        write(
            &*store,
            "svc",
            "name",
            MARKER,
            Some(16),
            "a value well over sixteen units long",
        )
        .unwrap();
        let raw = |user: &str| get(&*store, "svc", user).unwrap();
        assert_eq!(raw("name").as_deref(), Some("test-parts:3"));
        assert_eq!(raw("name#3").as_deref(), Some("long"));
        assert_eq!(
            read(&*store, "svc", "name", MARKER).unwrap().as_deref(),
            Some("a value well over sixteen units long")
        );
        remove(&*store, "svc", "name", MARKER).unwrap();
        assert!(raw("name").is_none() && raw("name#1").is_none() && raw("name#3").is_none());
    }

    #[test]
    fn a_shorter_value_leaves_no_old_part_and_one_that_looks_like_a_head_is_kept_in_parts() {
        let store = Store::new().unwrap();
        write(&*store, "svc", "name", MARKER, Some(4), "0123456789ab").unwrap();
        write(&*store, "svc", "name", MARKER, Some(4), "01").unwrap();
        assert!(get(&*store, "svc", "name#1").unwrap().is_none());
        assert_eq!(
            read(&*store, "svc", "name", MARKER).unwrap().as_deref(),
            Some("01")
        );
        write(&*store, "svc", "name", MARKER, None, "test-parts:9").unwrap();
        assert_eq!(
            read(&*store, "svc", "name", MARKER).unwrap().as_deref(),
            Some("test-parts:9")
        );
    }

    #[test]
    fn a_missing_part_is_an_error_not_a_shorter_value() {
        let store = Store::new().unwrap();
        write(&*store, "svc", "name", MARKER, Some(4), "0123456789ab").unwrap();
        entry(&*store, "svc", "name#2")
            .unwrap()
            .delete_credential()
            .unwrap();
        assert!(matches!(
            read(&*store, "svc", "name", MARKER),
            Err(Error::BadDataFormat(..))
        ));
        remove(&*store, "svc", "name", MARKER).unwrap();
        assert!(get(&*store, "svc", "name#3").unwrap().is_none());
    }
}
