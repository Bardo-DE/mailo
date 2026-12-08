use super::address::Endpoint;
use std::path::PathBuf;
use std::time::Duration;

/// Everything that can go wrong finding, starting or becoming the agent.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Another process holds the lock. Not a failure: it is the answer to "should I start?".
    #[error("an agent is already running for this user")]
    AlreadyRunning,
    /// An agent is alive and every connection slot is in use.
    ///
    /// Windows only in practice: a named pipe serves one client per instance and refuses the
    /// rest, where a Unix socket holds them in its backlog and says nothing. Distinct from
    /// "nobody home" because the right response is to knock again, never to start a rival.
    #[error("the agent is busy with another client")]
    Busy,
    /// The name is not one that can safely become a path or a pipe.
    #[error("{0:?} is not a usable agent name: ASCII letters, digits and '-' only")]
    InvalidName(String),
    /// Nothing in the environment says where a per-user runtime directory is.
    #[error("nowhere to put the socket: {0}")]
    NoRuntimeDir(&'static str),
    /// The socket path exceeds `sun_path`. Says all three numbers because nothing can be done
    /// about it without them.
    #[error("the socket path is {length} bytes and this platform allows {limit}: {}", path.display())]
    PathTooLong {
        path: PathBuf,
        length: usize,
        limit: usize,
    },
    /// A file or directory would not cooperate.
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The door would not open.
    #[error("cannot listen on {endpoint}: {source}")]
    Listen {
        endpoint: Endpoint,
        source: std::io::Error,
    },
    /// The door would not answer, for a reason other than being shut.
    #[error("cannot reach {endpoint}: {source}")]
    Connect {
        endpoint: Endpoint,
        source: std::io::Error,
    },
    /// An agent was started and never answered within the time allowed.
    #[error("started an agent and it did not answer within {}s", .0.as_secs())]
    NeverAnswered(Duration),
    /// The program was not told its own path, so there is no binary to start.
    #[error("the program's own path is not known, so it cannot start the agent")]
    NoExecutable,
    /// The agent process would not start.
    #[error("cannot start the agent: {0}")]
    Spawn(#[source] std::io::Error),
    /// A directory or file the agent's safety rests on is not this user's alone: it belongs to
    /// someone else, is a symlink, or is not what it should be. Nothing was started or trusted.
    #[error("{} is not a private directory or file of this user, so it was not used", .0.display())]
    Unsafe(PathBuf),
    /// The socket answered, but the process behind it is another user's. Nothing was sent.
    #[error("{0} is served by another user, so it was not used")]
    WrongOwner(Endpoint),
}

impl Error {
    pub(super) fn at(path: &std::path::Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }
}

impl From<Error> for mail_core::CoreError {
    fn from(error: Error) -> Self {
        Self::Door(Box::new(error))
    }
}
