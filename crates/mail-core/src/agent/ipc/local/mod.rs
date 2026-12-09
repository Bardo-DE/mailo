//! Find this user's agent, or start one: where its socket goes, whether one is already running,
//! and who starts it.
//!
//! The transport is [`interprocess`], which already unifies Unix domain sockets and Windows named
//! pipes behind one `Read + Write` stream. What it leaves to each program is the lifecycle around
//! the stream, and that is what is here: where the socket goes without exceeding `sun_path`
//! ([`address`]), how "one per user" is decided without a race ([`lock`]), who starts the agent
//! and how long a client waits, and what is left behind when the agent is killed rather than
//! asked to stop. The conversation itself (framing, versions, requests) is [`super::wire`]'s.
//!
//! ```no_run
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use mail_core::agent::ipc::local::{Agent, spawn};
//!
//! // In the agent process:
//! let agent = Agent::new("mailo", &mail_core::Environment::default())?;
//! let door = agent.listen()?; // or Err(Error::AlreadyRunning)
//! let _client = door.accept()?; // Read + Write, a socket here and a pipe on Windows
//!
//! // In the client process:
//! let _watch = agent.connect_or_start(
//!     || spawn(std::path::Path::new("/usr/bin/mailo"), &["watch"]),
//!     std::time::Duration::from_secs(5),
//! )?;
//! # Ok(())
//! # }
//! ```
//!
//! # What it guarantees
//!
//! - **The directory is the authentication.** On Unix the socket lives in a per-user directory
//!   that is created `0700` and used only if it is a real directory owned by this user. On Linux
//!   the owner of a connected socket is also asked of the kernel (`SO_PEERCRED`) before anything
//!   is sent. A Windows pipe is created for its owner alone.
//! - **One agent per user.** Enforced by an advisory file lock, not by looking at the socket.
//! - **A killed agent locks nobody out.** The kernel releases the lock with the process.
//! - **A client never deletes anything.** Knocking and tidying are different jobs; a stale socket
//!   is cleared by the agent that holds the lock.
//!
//! # The one difference it cannot hide
//!
//! A busy agent refuses on Windows and queues on Unix: a named pipe serves one client per
//! instance, where a socket holds pending connections in its backlog. [`Agent::connect`]
//! therefore has a third answer besides "reached" and "nobody home", [`Error::Busy`], and
//! [`Agent::connect_or_start`] treats it as proof of life rather than starting a rival.

pub mod address;
mod error;
pub mod lock;

pub use address::{Address, Endpoint, Environment, Host, address_on, here};
pub use error::Error;

use interprocess::ConnectWaitMode;
use interprocess::local_socket::{
    ConnectOptions, GenericFilePath, GenericNamespaced, ListenerOptions, prelude::*,
};
use std::path::Path;
use std::time::{Duration, Instant};

/// A connection, from either end. One type on every platform: a Unix domain socket here, a named
/// pipe there.
pub type Stream = interprocess::local_socket::Stream;

/// How often to knock while waiting for an agent just started.
const RETRY: Duration = Duration::from_millis(50);

/// How long one knock may take before it is abandoned.
///
/// `interprocess` defaults to waiting without bound, which on Windows is
/// `WaitNamedPipeW(NMPWAIT_WAIT_FOREVER)` when every instance of the pipe is busy: a client that
/// knocks mid-conversation would wait for ever. "Is anyone home?" is not a question that may take
/// unbounded time.
const KNOCK: Duration = Duration::from_secs(2);

/// The agent of one name, for this user, on this machine.
///
/// Built once and kept: it holds the environment it read, so a client and the agent it starts
/// agree on the address even if something changes `TMPDIR` underneath them.
#[derive(Debug, Clone)]
pub struct Agent {
    address: Address,
}

impl Agent {
    /// The agent called `name`, addressed by this platform's rules from what the program was
    /// started with.
    ///
    /// The name becomes a directory on Unix and part of a machine-wide pipe name on Windows, so
    /// it is limited to ASCII letters, digits and `-`. Keep it short: on macOS the whole socket
    /// path has 104 bytes to fit in, and `TMPDIR` has already spent forty of them.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidName`] when `name` is not allowed and [`Error::NoRuntimeDir`] when
    /// the environment names no directory to use.
    pub fn new(name: &str, env: &crate::Environment) -> Result<Self, Error> {
        Self::in_environment(name, here(), &Environment::from(env))
    }

    /// The same, told where it is and what the environment says.
    ///
    /// # Errors
    ///
    /// As [`Agent::new`].
    pub fn in_environment(name: &str, host: Host, env: &Environment) -> Result<Self, Error> {
        Ok(Self {
            address: address_on(name, host, env)?,
        })
    }

    /// The agent called `name` with everything under `dir`, for a test that must not touch the
    /// person's own runtime directory.
    ///
    /// # Errors
    ///
    /// As [`Agent::new`].
    pub fn within(name: &str, dir: &Path) -> Result<Self, Error> {
        Self::in_environment(name, here(), &Environment::within(dir))
    }

    /// Where it listens and where its lock is.
    #[must_use]
    pub fn address(&self) -> &Address {
        &self.address
    }

    /// The socket, for printing. `None` on Windows, where the address is a pipe name.
    #[must_use]
    pub fn socket(&self) -> Option<&Path> {
        match &self.address.endpoint {
            Endpoint::Socket(path) => Some(path),
            Endpoint::Pipe(_) => None,
        }
    }

    /// Become the agent, or report that another process already is.
    ///
    /// # Errors
    ///
    /// Returns [`Error::AlreadyRunning`] when another process is the agent, or the error of
    /// preparing the address or opening the door.
    pub fn listen(&self) -> Result<Listening, Error> {
        let held = lock::take(&self.address.lock)?;
        let socket = match &self.address.endpoint {
            Endpoint::Socket(path) => {
                if let Some(parent) = path.parent() {
                    // Checked again because this is where the socket goes, and a directory that
                    // is not ours must never receive it.
                    lock::private_dir(parent)?;
                }
                // Past the lock, so a socket still here was left by a process that is gone: a
                // live agent would still hold the lock. This is the only place a socket is
                // removed, and it does so knowing rather than inferring.
                if path.exists() {
                    std::fs::remove_file(path).map_err(|e| Error::at(path, e))?;
                }
                Some(path.clone())
            }
            Endpoint::Pipe(_) => None,
        };
        let listener = listener_options(&self.address.endpoint)?
            .create_sync()
            .map_err(|source| Error::Listen {
                endpoint: self.address.endpoint.clone(),
                source,
            })?;
        if let Some(path) = &socket {
            lock::owner_only(path);
        }
        Ok(Listening {
            listener,
            socket,
            _lock: held,
        })
    }

    /// Knock. `Ok(None)` means nobody is home.
    ///
    /// Nothing is removed here, ever: a client that tidies races every other client, so clearing
    /// a stale socket is [`Agent::listen`]'s job, under the lock that proves it is nobody's.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when an agent is alive and cannot take another client,
    /// [`Error::WrongOwner`] when the socket is served by another user, and [`Error::Connect`]
    /// when the connection fails for a reason other than nobody listening.
    pub fn connect(&self) -> Result<Option<Stream>, Error> {
        let endpoint = &self.address.endpoint;
        let name = match endpoint {
            Endpoint::Socket(path) => {
                if !path.exists() {
                    return Ok(None);
                }
                path.as_os_str()
                    .to_fs_name::<GenericFilePath>()
                    .map_err(|e| Error::at(path, e))?
            }
            Endpoint::Pipe(pipe) => {
                pipe.as_str()
                    .to_ns_name::<GenericNamespaced>()
                    .map_err(|source| Error::Connect {
                        endpoint: endpoint.clone(),
                        source,
                    })?
            }
        };
        let reached = ConnectOptions::new()
            .name(name)
            .wait_mode(ConnectWaitMode::Timeout(KNOCK))
            .connect_sync();
        match reached {
            Ok(stream) => {
                same_owner(&stream, endpoint)?;
                Ok(Some(stream))
            }
            // The ways "nobody is home" arrives: a socket whose listener has gone refuses, a race
            // with an agent tidying on the way out finds nothing, and a Windows pipe that was
            // never created is not found.
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionRefused
                        | std::io::ErrorKind::NotFound
                        | std::io::ErrorKind::ConnectionReset
                ) =>
            {
                Ok(None)
            }
            // Somebody is home and cannot come to the door. Its own answer, because the right
            // response is to knock again: starting a second agent would start a rival to one
            // that is demonstrably alive.
            Err(e) if busy(&e) => Err(Error::Busy),
            Err(source) => Err(Error::Connect {
                endpoint: endpoint.clone(),
                source,
            }),
        }
    }

    /// Knock, and start one if nobody answers.
    ///
    /// `start` is a closure because how an agent is launched is the caller's to decide; [`spawn`]
    /// is the usual one. `wait` is process startup, not the agent's first piece of work: an
    /// agent takes its lock and opens its door before it does anything slow, so this can stay
    /// small.
    ///
    /// # Errors
    ///
    /// Returns the error of `start`, [`Error::NeverAnswered`] when nobody answers within `wait`,
    /// or any error [`Agent::connect`] gives other than [`Error::Busy`].
    pub fn connect_or_start(
        &self,
        start: impl FnOnce() -> Result<(), Error>,
        wait: Duration,
    ) -> Result<Stream, Error> {
        match self.connect() {
            Ok(Some(live)) => return Ok(live),
            Ok(None) => start()?,
            // Busy means an agent is alive and occupied: go straight to waiting, without
            // starting a rival.
            Err(Error::Busy) => {}
            Err(other) => return Err(other),
        }
        // Real time: it waits for a real process to open its socket.
        let deadline = Instant::now() + wait;
        loop {
            match self.connect() {
                Ok(Some(live)) => return Ok(live),
                Ok(None) | Err(Error::Busy) => {}
                Err(other) => return Err(other),
            }
            if Instant::now() >= deadline {
                return Err(Error::NeverAnswered(wait));
            }
            std::thread::sleep(RETRY);
        }
    }

    /// Is one running? Asked by knocking, which takes nothing and creates nothing.
    ///
    /// The agent sees one client that connects and closes without a word, so it must treat an
    /// empty connection as nothing. Racy by nature, so it is for reporting to a person, never
    /// for deciding whether to start: [`Agent::listen`] is that decision, in one step.
    #[must_use]
    pub fn is_running(&self) -> bool {
        // A reply or a busy answer is proof of life. Anything else, including a socket that
        // belongs to another user, is "no": the caller is not looking for that agent.
        matches!(self.connect(), Ok(Some(_)) | Err(Error::Busy))
    }
}

/// Listening, and the proof that we are the only one doing so.
///
/// The listener and the lock are one value because their lifetimes are one fact: while this
/// exists, this user has exactly one agent, and when it goes the socket goes with it.
#[derive(Debug)]
pub struct Listening {
    listener: interprocess::local_socket::Listener,
    /// The socket to unlink on the way out. `None` on Windows, where a pipe is not a file and
    /// vanishes with the process that made it.
    socket: Option<std::path::PathBuf>,
    /// Held because dropping it releases the lock.
    _lock: lock::Held,
}

impl Listening {
    /// Wait for the next client.
    ///
    /// # Errors
    ///
    /// Returns the I/O error of accepting the connection.
    pub fn accept(&self) -> std::io::Result<Stream> {
        self.listener.accept()
    }

    /// Every client, for as long as the door stands.
    pub fn incoming(&self) -> impl Iterator<Item = std::io::Result<Stream>> + '_ {
        std::iter::repeat_with(move || self.accept())
    }
}

impl Drop for Listening {
    /// Unlink first, release second. The lock is a field, so it is dropped after this body runs:
    /// an agent waiting on the lock never sees the moment where the lock is free and the old
    /// socket is still on disk.
    fn drop(&mut self) {
        if let Some(socket) = &self.socket {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "one left behind is stale, and the next agent clears it under the lock"
            )]
            let _ = std::fs::remove_file(socket);
        }
    }
}

/// The listener's settings, which are mostly one setting.
fn listener_options(endpoint: &Endpoint) -> Result<ListenerOptions<'_>, Error> {
    // `reclaim_name` is `interprocess`'s own answer to the stale socket: delete it and carry on.
    // Off, because it cannot tell a dead agent's socket from a live one's. The lock already
    // decided, and by now the socket has been cleared under it.
    let options = ListenerOptions::new().reclaim_name(false);
    // A pipe, unlike the socket's directory, has no owner check: the default descriptor lets any
    // local user connect. Only the pipe's owner (`OW`) may.
    #[cfg(windows)]
    let options = {
        use interprocess::os::windows::local_socket::ListenerOptionsExt as _;
        use interprocess::os::windows::security_descriptor::SecurityDescriptor;
        let sddl =
            widestring::U16CString::from_str("D:P(A;;GA;;;OW)").map_err(|e| Error::Listen {
                endpoint: endpoint.clone(),
                source: std::io::Error::new(std::io::ErrorKind::InvalidData, e),
            })?;
        let descriptor =
            SecurityDescriptor::deserialize(&sddl).map_err(|source| Error::Listen {
                endpoint: endpoint.clone(),
                source,
            })?;
        options.security_descriptor(descriptor)
    };
    Ok(match endpoint {
        Endpoint::Socket(path) => options.name(
            path.as_os_str()
                .to_fs_name::<GenericFilePath>()
                .map_err(|e| Error::at(path, e))?,
        ),
        Endpoint::Pipe(name) => options.name(
            name.as_str()
                .to_ns_name::<GenericNamespaced>()
                .map_err(|source| Error::Listen {
                    endpoint: endpoint.clone(),
                    source,
                })?,
        ),
    })
}

/// Refuse a socket whose other end is another user's process.
///
/// The directory's permissions keep other users out of the path, but a runtime directory aimed at
/// a shared place is not ours to prevent, and a client that sent a request to another user's
/// listener could not take it back. So the kernel is asked who is on the other end
/// (`SO_PEERCRED`) before anything is sent. Linux only: other Unixes keep the directory check.
#[cfg(target_os = "linux")]
fn same_owner(stream: &Stream, endpoint: &Endpoint) -> Result<(), Error> {
    #[allow(
        unreachable_patterns,
        reason = "the other `Stream` variants exist only on other platforms; where they do not, the wildcard is unreachable"
    )]
    match stream {
        Stream::UdSocket(socket) => {
            let peer = rustix::net::sockopt::socket_peercred(socket.inner()).map_err(|e| {
                Error::Connect {
                    endpoint: endpoint.clone(),
                    source: e.into(),
                }
            })?;
            if peer.uid == rustix::process::geteuid() {
                Ok(())
            } else {
                Err(Error::WrongOwner(endpoint.clone()))
            }
        }
        _ => Ok(()),
    }
}

#[cfg(not(target_os = "linux"))]
fn same_owner(_stream: &Stream, _endpoint: &Endpoint) -> Result<(), Error> {
    Ok(())
}

/// "Someone is home but cannot come to the door."
///
/// Windows named pipes serve one client per instance, so a busy agent refuses where a Unix socket
/// would queue. The kinds are checked as well as the raw code because which one `ERROR_PIPE_BUSY`
/// maps to has moved between Rust releases.
fn busy(e: &std::io::Error) -> bool {
    const ERROR_PIPE_BUSY: i32 = 231;
    matches!(
        e.kind(),
        std::io::ErrorKind::ResourceBusy
            | std::io::ErrorKind::TimedOut
            | std::io::ErrorKind::WouldBlock
    ) || e.raw_os_error() == Some(ERROR_PIPE_BUSY)
}

/// Launch this same executable, detached, with the given arguments.
///
/// `exe` is the program's own path, which the caller knows (`std::env::current_exe`), rather than
/// a name on `PATH`: the agent a client starts must be the build the client came from, or an upgrade leaves a new client talking to whichever old binary was
/// installed first. The child's output goes nowhere, so an agent never scribbles over the
/// terminal of whichever client started it. On Unix it gets a process group of its own, so the
/// Ctrl-C that interrupts the client does not kill it.
///
/// On Windows the agent inherits the starting client's inheritable handles (the standard library
/// has no stable way to say otherwise), so a client whose stdout is a pipe read to end-of-file
/// does not see it end while the agent lives; have such a client write to a file.
///
/// # Errors
///
/// Returns [`Error::Spawn`] when `exe` cannot be started.
pub fn spawn(exe: &Path, args: &[&str]) -> Result<(), Error> {
    let mut command = std::process::Command::new(exe);
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    detach(&mut command);
    let mut child = command.spawn().map_err(Error::Spawn)?;
    #[expect(
        clippy::let_underscore_must_use,
        reason = "failing to start the reaping thread costs only a zombie"
    )]
    let _ = std::thread::Builder::new()
        .name("mailo-agent-reap".to_owned())
        .spawn(move || {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "its exit status is the agent's own business"
            )]
            let _ = child.wait();
        });
    Ok(())
}

/// Cut the agent loose from the console that started it.
#[cfg(windows)]
fn detach(command: &mut std::process::Command) {
    use std::os::windows::process::CommandExt as _;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
}

#[cfg(unix)]
fn detach(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt as _;
    command.process_group(0);
}
