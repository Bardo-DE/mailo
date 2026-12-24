//! macOS's half of [`super`]: no session bus, so the running window listens on a Unix socket in
//! the user's temporary directory, and AppKit's own events (a URL opened, the Dock icon clicked
//! again) reach it through the application delegate in `mail-appkit`.
//!
//! Two ways in, one listener. `mailo open <thread>` from a terminal or a banner's helper is a
//! second process: [`deliver`] writes the conversation's URI to the socket and waits for the
//! window's `ok`. The system's own launch of an app that is already running is not a second
//! process at all: LaunchServices tells the one running ([`serve`] hears the URL,
//! [`hear_reopen`] the Dock icon). The socket is also how a second `mailo` with nothing to do
//! raises the window instead of opening another.
//!
//! One line per request: `mailo:thread/<id>`, or `mailo:activate` for the window alone. A path the
//! socket cannot have (too long for `sockaddr_un`, no home) means no hand-off, as no bus does on
//! Linux.

use super::Asked;
use mail_core::client::profile::ProfileId;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// How long either end waits on the other before giving up: both are on this machine.
const PATIENCE: Duration = Duration::from_secs(1);

/// Where the running window listens: `mailo-<hash>.sock` in the per-user temporary directory,
/// named by this user's state directory. A socket path is limited to about a hundred bytes, which
/// `~/Library/Application Support/mailo/` plus a name can pass (a long account name, a test's
/// scratch home), and `$TMPDIR` on macOS is already the user's own. Hashing the state directory
/// keeps two different homes, a test's and the person's, from sharing one window; and the
/// Profile is hashed in after it, so each Profile's window has a socket of its own. The default
/// Profile's is the one it had before Profiles.
fn socket_path(profile: &ProfileId) -> Option<PathBuf> {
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
pub async fn deliver(profile: &ProfileId, uri: &str, _token: Option<&str>) -> bool {
    let Some(path) = socket_path(profile) else {
        return false;
    };
    let uri = uri.to_owned();
    // The socket is a blocking one, with a second's patience at each end.
    let sent = tokio::task::spawn_blocking(move || send(&path, &uri)).await;
    matches!(sent, Ok(true))
}

/// Write `uri` as a line to the socket at `path` and wait for the window's `ok`: true when it
/// answered.
fn send(path: &Path, uri: &str) -> bool {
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

/// No request is longer than a URI of ours; a client that sends more is not one.
const LONGEST_LINE: u64 = 512;

/// What hears each ask.
type Heard = Arc<dyn Fn(Asked) + Send + Sync>;

/// A window's answering. The listening thread and AppKit's handler last as long as the process.
#[derive(Debug)]
pub struct Serving;

/// Start answering on the socket and hearing the URLs the system opens with mailo, or `None` when
/// there is no place for a socket or another window already holds it (this one then simply is not
/// handed to). Call it on the main thread, before the event loop: the URL a cold launch carries
/// is delivered when the loop first runs. The socket is answered on a thread of its own, so the
/// application's runtime is not used.
pub fn serve(
    profile: &ProfileId,
    _runtime: &tokio::runtime::Handle,
    heard: impl Fn(Asked) + Send + Sync + 'static,
) -> std::io::Result<Option<Serving>> {
    let Some(path) = socket_path(profile) else {
        return Ok(None);
    };
    let heard: Heard = Arc::new(heard);
    let serving = serve_at(&path, Arc::clone(&heard))?;
    if serving.is_some() {
        hear_urls(heard);
    }
    Ok(serving)
}

fn serve_at(path: &Path, heard: Heard) -> std::io::Result<Option<Serving>> {
    let Some(listener) = bind(path)? else {
        return Ok(None);
    };
    std::thread::Builder::new()
        .name("mailo-handoff".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                answer(stream, &*heard);
            }
        })?;
    Ok(Some(Serving))
}

/// The listener on `path`; `Ok(None)` when a live window already answers there. A socket file
/// nobody answers on (a window that was killed) is replaced.
fn bind(path: &Path) -> std::io::Result<Option<UnixListener>> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if UnixStream::connect(path).is_ok() {
        return Ok(None);
    }
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(Some(listener))
}

/// Read one request line, hand on what it asks, and say `ok`.
fn answer(stream: UnixStream, heard: &(dyn Fn(Asked) + Send + Sync)) {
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
    let mut line = String::new();
    let Ok(reader) = stream.try_clone() else {
        return;
    };
    if BufReader::new(reader.take(LONGEST_LINE))
        .read_line(&mut line)
        .is_err()
    {
        return;
    }
    heard(Asked {
        uris: vec![line.trim_end().to_owned()],
        token: None,
    });
    #[expect(
        clippy::let_underscore_must_use,
        reason = "a peer that has gone needs no answer"
    )]
    let _ = (&stream).write_all(b"ok\n");
}

fn hear_urls(heard: Heard) {
    let set = mail_appkit::hear_urls(move |url| {
        heard(Asked {
            uris: vec![url],
            token: None,
        });
    });
    if !set {
        eprintln!("a URL opened with mailo is not heard: no Apple event handler");
    }
}

/// Have `again` hear the Dock icon clicked while the app runs. Main thread only, and only once the
/// event loop exists (`mail_appkit::hear_reopen`); false when it could not.
pub fn hear_reopen(again: impl Fn() + 'static) -> bool {
    mail_appkit::hear_reopen(again)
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

    /// A listener on `path`, and what it hears.
    fn listening(path: &Path) -> (Option<Serving>, std::sync::mpsc::Receiver<Asked>) {
        let (sender, heard) = std::sync::mpsc::channel();
        let sender = std::sync::Mutex::new(sender);
        let serving = serve_at(
            path,
            Arc::new(move |asked| {
                sender.lock().unwrap().send(asked).unwrap();
            }),
        )
        .expect("a socket");
        (serving, heard)
    }
    #[test]
    fn a_line_sent_to_the_socket_is_heard_as_it_was_written_and_acknowledged() {
        let dir = tempfile::tempdir().expect("a scratch directory");
        let path = dir.path().join("h.sock");
        let (serving, heard) = listening(&path);
        assert!(serving.is_some());

        assert!(send(&path, "mailto:a@example.test?subject=hi"));
        assert_eq!(
            heard.try_recv(),
            Ok(Asked {
                uris: vec!["mailto:a@example.test?subject=hi".to_owned()],
                token: None
            })
        );
    }
    #[test]
    fn a_second_window_does_not_take_the_socket_and_a_dead_one_is_replaced() {
        let dir = tempfile::tempdir().expect("a scratch directory");
        let path = dir.path().join("h.sock");
        let (first, _heard) = listening(&path);
        assert!(first.is_some(), "the first window serves");
        assert!(listening(&path).0.is_none(), "a live window keeps it");

        // A window that was killed leaves the file and nobody behind it.
        let stale = dir.path().join("stale.sock");
        drop(UnixListener::bind(&stale).expect("a socket"));
        assert!(stale.exists());
        assert!(listening(&stale).0.is_some(), "a dead socket is replaced");
    }
}
