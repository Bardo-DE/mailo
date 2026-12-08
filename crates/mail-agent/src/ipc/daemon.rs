//! The daemon end: bind the socket, answer clients, tidy up on the way out.
//!
//! What runs behind the door is still `sync::run`. Holding IDLE connections here — which is the
//! point of having a daemon at all — is the next step, and it is `sync::watcher` with its output
//! going to clients instead of to a terminal. Until then a `mailo watch` holds them, and keeps a
//! door of its own for the window to listen at (`super::watching`).

use super::door::{self, Answer};
use super::wire::{Request, Response};
use mail_core::CoreError;
use mail_store::SqliteStore;
use std::path::PathBuf;
use std::sync::Arc;

/// What to do when a client asks for a pass.
///
/// A parameter rather than a call to `sync::run`, because the doorman should not know what is
/// behind the door: this file is the transport, and a test of it should not have to build a mail
/// engine in order to knock.
pub type Pass = Arc<dyn Fn(Arc<SqliteStore>) + Send + Sync>;

/// Where the daemon is listening, said once the door is bound and before the first client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listening {
    /// A socket in the filesystem.
    Socket(PathBuf),
    /// Anywhere else a [`super::local::Address`] can name, as its endpoint reads.
    Endpoint(String),
}

/// Why `serve` returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// A client asked it to stop.
    Stopped,
    /// The door closed without being asked to.
    Closed,
}

/// Serve clients until told to stop — `mailo daemon`. `announce` is told where the daemon
/// listens once it does, so whatever started it can say so.
///
/// One connection at a time; see [`door::door`] for why that is enough.
pub fn serve(
    env: &mail_core::Environment,
    store: Arc<SqliteStore>,
    pass: Pass,
    announce: impl FnOnce(&Listening),
) -> Result<Ended, CoreError> {
    let agent = crate::ipc::agent(env)?;
    // The lock inside this value is what makes "one daemon per user" true, and dropping it is
    // what removes the socket, so it is held for the whole of `serve`. `Err(AlreadyRunning)` is
    // the answer to "should I start?", and it is a kernel fact rather than a guess about a file.
    let listening = agent.listen().map_err(|e| match e {
        // Said in this program's words. `local` has to call it an agent because it does not know
        // what it is holding the door for; here it is a daemon, and the remedy is a command the
        // reader can type.
        super::local::Error::AlreadyRunning => CoreError::DaemonRunning,
        other => CoreError::from(other),
    })?;
    announce(&match agent.socket() {
        Some(path) => Listening::Socket(path.to_path_buf()),
        None => Listening::Endpoint(agent.address().endpoint.to_string()),
    });

    let mut stopped = false;
    door::door(&listening, |request| match request {
        Request::Ping => Answer::Say(door::pong()),
        Request::SyncNow => {
            // A thread, and the answer goes back before it finishes: a first sync measured
            // 84 seconds against the real accounts, and a doorman that waited for it would
            // answer nobody else meanwhile — and a request that waited would be one nothing
            // could cancel.
            let store = store.clone();
            let pass = pass.clone();
            std::thread::spawn(move || pass(store));
            Answer::Say(Response::Started)
        }
        Request::Shutdown => {
            stopped = true;
            Answer::Last(Response::Stopping)
        }
    });
    Ok(if stopped {
        Ended::Stopped
    } else {
        Ended::Closed
    })
}
