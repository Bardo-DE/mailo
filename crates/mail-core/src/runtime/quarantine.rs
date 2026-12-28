//! The mark a system puts on a file that came from somewhere else, put on every file mailo writes
//! out of a message: an attachment, a saved message, an invitation. It makes the system ask
//! before opening a marked program or script, as it does for one a browser downloaded; an
//! unmarked one it opens without a word. On macOS it is the quarantine attribute Gatekeeper reads,
//! on Windows the Mark of the Web, the file's `Zone.Identifier` stream. Other systems keep no such
//! mark.

use jiff::Timestamp;
use std::path::Path;

/// The extended attribute macOS reads.
#[cfg(target_os = "macos")]
const ATTRIBUTE: &str = "com.apple.quarantine";

/// What Windows reads in a file's `Zone.Identifier` stream: zone 3 is the internet.
#[cfg(windows)]
const ZONE: &str = "[ZoneTransfer]\r\nZoneId=3\r\n";

/// The attribute's value: `flags;time;agent;event`. `0081` is a download no one has approved
/// yet, the time is seconds since 1970 in hexadecimal, and the event is left empty.
pub fn value(agent: &str, now: Timestamp) -> String {
    format!("0081;{:08x};{agent};", now.as_second().max(0))
}

/// Mark `path` as come from elsewhere, written by `agent` at `now`.
///
/// # Errors
/// When the attribute cannot be set: a file system that keeps no extended attributes.
#[cfg(target_os = "macos")]
pub fn mark(path: &Path, agent: &str, now: Timestamp) -> std::io::Result<()> {
    xattr::set(path, ATTRIBUTE, value(agent, now).as_bytes())
}

/// Mark `path` as come from elsewhere. Windows keeps only the zone, so `agent` and `now` are not
/// written.
///
/// # Errors
/// When the stream cannot be written: a file system that keeps no streams.
#[cfg(windows)]
pub fn mark(path: &Path, _agent: &str, _now: Timestamp) -> std::io::Result<()> {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    std::fs::write(stream, ZONE)
}

/// Nothing to mark off macOS and Windows.
///
/// # Errors
/// Never.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn mark(_path: &Path, _agent: &str, _now: Timestamp) -> std::io::Result<()> {
    Ok(())
}

/// [`mark`], at the time it is now.
///
/// # Errors
/// As [`mark`].
pub fn mark_now(path: &Path, agent: &str) -> std::io::Result<()> {
    mark(path, agent, Timestamp::now())
}

/// The mark on `path`, if it has one.
#[cfg(target_os = "macos")]
pub fn read(path: &Path) -> Option<String> {
    // Unreadable or not text is the same answer as no mark: there is none to go by.
    let bytes = xattr::get(path, ATTRIBUTE).ok()??;
    String::from_utf8(bytes).ok() // As above.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_value_is_an_unapproved_download_at_its_time_by_its_agent() {
        let at = jiff::civil::date(2026, 10, 24)
            .at(0, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp();
        assert_eq!(
            value("mailo", at),
            format!("0081;{:08x};mailo;", at.as_second())
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_marked_file_is_from_the_internet_zone_and_keeps_its_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x.cmd");
        std::fs::write(&file, b"echo hi").unwrap();
        mark(&file, "mailo", Timestamp::UNIX_EPOCH).unwrap();
        let mut stream = file.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        assert_eq!(std::fs::read_to_string(stream).unwrap(), ZONE);
        assert_eq!(std::fs::read(&file).unwrap(), b"echo hi");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_marked_file_reads_back_its_mark() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x.command");
        std::fs::write(&file, b"echo hi").unwrap();
        assert_eq!(read(&file), None);
        let at = jiff::civil::date(2026, 10, 24)
            .at(0, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp();
        mark(&file, "mailo", at).unwrap();
        assert_eq!(read(&file), Some(value("mailo", at)));
    }
}
