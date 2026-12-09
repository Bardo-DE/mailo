//! macOS's half of [`super`] that calls: no session bus, so the running window listens on a Unix
//! socket in the user's temporary directory (`mail-ui`'s `handoff`), and a second `mailo` writes
//! one line to it.
//!
//! One line per request: `mailo:thread/<id>`, or `mailo:activate` for the window alone. A path the
//! socket cannot have (too long for `sockaddr_un`, no home) means no hand-off, as no bus does on
//! Linux.

use mail_core::client::profile::ProfileId;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long either end waits on the other before giving up: both are on this machine.
pub const PATIENCE: Duration = Duration::from_secs(1);

/// Where the running window listens: `mailo-<hash>.sock` in the per-user temporary directory,
/// named by this user's state directory. A socket path is limited to about a hundred bytes, which
/// `~/Library/Application Support/mailo/` plus a name can pass (a long account name, a test's
/// scratch home), and `$TMPDIR` on macOS is already the user's own. Hashing the state directory
/// keeps two different homes, a test's and the person's, from sharing one window; and the
/// Profile is hashed in after it, so each Profile's window has a socket of its own. The default
/// Profile's is the one it had before Profiles.
pub fn socket_path(profile: &ProfileId) -> Option<PathBuf> {
    let state = mail_core::client::config::state_dir()?;
    Some(std::env::temp_dir().join(socket_name(state.as_os_str().as_bytes(), profile)))
}

/// The socket's file name for the state directory `state` and `profile`.
fn socket_name(state: &[u8], profile: &ProfileId) -> String {
    let mut named = state.to_vec();
    if !profile.is_default() {
        named.push(0);
        named.extend_from_slice(profile.as_str().as_bytes());
    }
    format!("mailo-{:016x}.sock", fnv1a(&named))
}

/// FNV-1a: a hash that never changes between releases, since an old window and a new `mailo open`
/// must find the same socket.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Hand the ask written as `uri` to the running window. True when a window took it; false when none is running, and
/// then the caller opens a window of its own. macOS has no activation token to hand over, so there
/// is none to take.
pub fn deliver(profile: &ProfileId, uri: &str, _token: Option<&str>) -> bool {
    socket_path(profile).is_some_and(|path| send(&path, uri))
}

/// Write `uri` as a line to the socket at `path` and wait for the window's `ok`: true when it
/// answered.
pub fn send(path: &Path, uri: &str) -> bool {
    let Ok(mut stream) = UnixStream::connect(path) else {
        return false;
    };
    #[expect(
        clippy::let_underscore_must_use,
        reason = "a stream that takes no timeout waits as it did"
    )]
    let _ = stream.set_read_timeout(Some(PATIENCE));
    #[expect(
        clippy::let_underscore_must_use,
        reason = "a stream that takes no timeout waits as it did"
    )]
    let _ = stream.set_write_timeout(Some(PATIENCE));
    if stream.write_all(format!("{uri}\n").as_bytes()).is_err() {
        return false;
    }
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply).is_ok() && reply == "ok\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_socket_name_is_stable_per_home_and_short_enough_for_a_socket() {
        assert_eq!(fnv1a(b"/a"), fnv1a(b"/a"));
        assert_ne!(fnv1a(b"/a"), fnv1a(b"/b"));
        // The hash is part of a name two releases must agree on.
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        let path = socket_path(&ProfileId::default()).expect("a state directory");
        assert!(path.as_os_str().len() < 100, "{path:?}");
    }
    /// The default Profile keeps the socket it had before Profiles; each other has its own.
    #[test]
    fn each_profile_has_a_socket_of_its_own() {
        let work = ProfileId::try_from("1a2b3c4d".to_owned()).expect("a profile id");
        let default = socket_name(b"/state", &ProfileId::default());
        assert_eq!(default, format!("mailo-{:016x}.sock", fnv1a(b"/state")));
        assert_ne!(socket_name(b"/state", &work), default);
    }
    #[test]
    fn nothing_listening_is_no_delivery() {
        let dir = tempfile::tempdir().expect("a scratch directory");
        assert!(!send(
            &dir.path().join("none.sock"),
            "mailo:thread/00000000-0000-0000-0000-000000001234"
        ));
    }
}
