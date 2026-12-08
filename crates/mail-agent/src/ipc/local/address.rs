//! Where this user's agent listens, and where the lock that proves it is running lives.
//!
//! Every platform difference in this module is decided by [`address_on`], which takes the
//! environment as arguments rather than reading it, so the macOS and Windows answers are tested
//! from whatever machine runs `cargo test`.

use super::Error;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Which platform's rules to apply.
///
/// A value rather than a `cfg!`, so every branch is reachable from a test anywhere. The real one
/// is chosen once, in [`here`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Host {
    Linux,
    Mac,
    Windows,
}

/// What clients connect to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    /// A Unix domain socket at this path. Linux and macOS.
    Socket(PathBuf),
    /// A named pipe. Windows, whose `AF_UNIX` support is in the OS but not in the standard library.
    Pipe(String),
}

impl std::fmt::Display for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Socket(path) => write!(f, "{}", path.display()),
            Self::Pipe(name) => write!(f, "pipe {name}"),
        }
    }
}

/// An agent's two addresses: the one clients knock on, and the one the kernel arbitrates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    /// Where to connect.
    pub endpoint: Endpoint,
    /// The file whose lock means "this user's agent is running".
    ///
    /// Separate from the endpoint because a socket cannot be locked and a pipe is not a file at
    /// all, and because the lock has to outlive the endpoint being replaced.
    pub lock: PathBuf,
}

/// What [`address_on`] reads, gathered rather than looked up. Every field is missing on some real
/// system, and the rules say what happens then instead of panicking or guessing.
#[derive(Debug, Default, Clone)]
pub struct Environment {
    /// `XDG_RUNTIME_DIR`. Linux: tmpfs, `0700`, emptied when the session ends, which is the
    /// lifetime a socket wants.
    pub runtime_dir: Option<OsString>,
    /// `TMPDIR` on Unix, `TEMP` on Windows. On macOS this is per-user and private
    /// (`/var/folders/...`), the closest thing that platform has to a runtime directory.
    pub tmpdir: Option<OsString>,
    /// `HOME`, or `USERPROFILE` on Windows.
    pub home: Option<OsString>,
    /// `LOCALAPPDATA`. Windows only, and where its lock file goes.
    pub local_app_data: Option<OsString>,
    /// `USER`, or `USERNAME` on Windows. Used only to name a pipe, whose namespace is shared by
    /// every session on the machine.
    pub user: Option<String>,
}

impl From<&mail_core::Environment> for Environment {
    /// What the program was started with, as the address rules read it. A runtime or home
    /// directory that is not an absolute path is ignored, as the XDG rules say; without a
    /// runtime directory the one the login manager makes for this user is used if it is there.
    fn from(given: &mail_core::Environment) -> Self {
        let absolute = |value: &Option<OsString>| {
            value
                .as_ref()
                .filter(|value| Path::new(value).is_absolute())
                .cloned()
        };
        Self {
            runtime_dir: absolute(&given.runtime_dir).or_else(runtime_dir_by_uid),
            tmpdir: given.tmpdir.clone(),
            home: absolute(&given.home),
            local_app_data: given.local_app_data.clone(),
            user: given.user.clone(),
        }
    }
}

impl Environment {
    /// An environment whose every directory is `dir`, for a test that must never touch the
    /// person's own. The directory's name stands in for the user, so two tests' pipes (a pipe's
    /// namespace is the machine's, not the directory's) stay apart.
    #[must_use]
    pub fn within(dir: &Path) -> Self {
        let dir_name = dir.as_os_str().to_owned();
        Self {
            runtime_dir: Some(dir_name.clone()),
            tmpdir: Some(dir_name.clone()),
            home: None,
            local_app_data: Some(dir_name),
            user: Some(
                dir.file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("test")
                    .to_owned(),
            ),
        }
    }
}

/// This user's runtime directory found by who they are, for a session that never set
/// `XDG_RUNTIME_DIR` (an ssh login without a session manager is the usual one).
///
/// `/run/user/<uid>` is where the login manager makes it, so it is used when it is a directory
/// this user owns. Without it the address falls back to `$HOME/.cache`, which a cache cleaner is
/// allowed to empty; that fallback is kept for the machines that have nothing better.
#[cfg(target_os = "linux")]
fn runtime_dir_by_uid() -> Option<OsString> {
    use std::os::unix::fs::MetadataExt as _;
    let uid = rustix::process::getuid().as_raw();
    let path = PathBuf::from(format!("/run/user/{uid}"));
    // No such directory, or one we cannot read: the next fallback is used.
    let meta = std::fs::metadata(&path).ok()?;
    (meta.is_dir() && meta.uid() == uid).then(|| path.into_os_string())
}

#[cfg(not(target_os = "linux"))]
fn runtime_dir_by_uid() -> Option<OsString> {
    None
}

/// The longest a Unix socket path may be, including its terminating NUL.
///
/// `sun_path` is 108 bytes on Linux and 104 on macOS, and the limit is not advisory: a longer
/// path is silently truncated by some libcs and refused by others, and a truncated one binds
/// somewhere nobody asked for.
#[must_use]
pub const fn sun_path_limit(host: Host) -> usize {
    match host {
        Host::Mac => 104,
        Host::Linux | Host::Windows => 108,
    }
}

/// Which platform this build is for.
#[must_use]
pub const fn here() -> Host {
    if cfg!(target_os = "macos") {
        Host::Mac
    } else if cfg!(windows) {
        Host::Windows
    } else {
        Host::Linux
    }
}

/// Where an agent called `name` listens for this user, given an environment.
///
/// The order within each platform is "the right directory, then one that always exists": a login
/// shell over ssh often has no `XDG_RUNTIME_DIR`, and refusing to run there would make the agent
/// unavailable in the session most likely to want a command-line client.
///
/// # Errors
///
/// Returns [`Error::InvalidName`] when `name` is not allowed and [`Error::NoRuntimeDir`] when the
/// environment names no directory to use.
pub fn address_on(name: &str, host: Host, env: &Environment) -> Result<Address, Error> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        // Refused rather than escaped: the name reaches a filesystem path on two platforms and a
        // machine-wide namespace on the third.
        return Err(Error::InvalidName(name.to_owned()));
    }

    match host {
        Host::Windows => {
            // One pipe namespace for the whole machine, so the name carries the user: two people
            // signed in to one Windows box are two agents.
            let user = env.user.as_deref().unwrap_or("default");
            let dir = env
                .local_app_data
                .as_ref()
                .map(PathBuf::from)
                .or_else(|| env.tmpdir.as_ref().map(PathBuf::from))
                .ok_or(Error::NoRuntimeDir("neither LOCALAPPDATA nor TEMP is set"))?;
            Ok(Address {
                endpoint: Endpoint::Pipe(format!("{name}-{user}")),
                lock: dir.join(name).join("agent.lock"),
            })
        }
        Host::Linux => {
            let dir = env
                .runtime_dir
                .as_ref()
                .map(PathBuf::from)
                .or_else(|| env.home.as_ref().map(|h| PathBuf::from(h).join(".cache")))
                .ok_or(Error::NoRuntimeDir(
                    "neither XDG_RUNTIME_DIR nor HOME is set",
                ))?;
            socket_address(&dir, name, host)
        }
        Host::Mac => {
            // macOS has no XDG_RUNTIME_DIR. Its `TMPDIR` is per-user and private, which is the
            // property that matters; `/tmp` would put the socket where every account can see it.
            let dir = env
                .tmpdir
                .as_ref()
                .map(PathBuf::from)
                .or_else(|| {
                    env.home
                        .as_ref()
                        .map(|h| PathBuf::from(h).join("Library/Caches"))
                })
                .ok_or(Error::NoRuntimeDir("neither TMPDIR nor HOME is set"))?;
            socket_address(&dir, name, host)
        }
    }
}

/// The Unix socket and lock for `name` under `dir`, refused if the socket path will not fit.
fn socket_address(dir: &Path, name: &str, host: Host) -> Result<Address, Error> {
    let home = dir.join(name);
    let socket = home.join("agent.sock");
    let length = socket.as_os_str().len() + 1; // the NUL
    if length > sun_path_limit(host) {
        return Err(Error::PathTooLong {
            path: socket,
            length,
            limit: sun_path_limit(host),
        });
    }
    Ok(Address {
        endpoint: Endpoint::Socket(socket),
        lock: home.join("agent.lock"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(text: &str) -> OsString {
        OsString::from(text)
    }

    #[test]
    fn where_each_platform_puts_its_agent() {
        let env = Environment {
            runtime_dir: Some(os("/run/user/1000")),
            tmpdir: Some(os("/var/folders/qw/T")),
            home: Some(os("/home/me")),
            local_app_data: Some(os("C:/Users/me/AppData/Local")),
            user: Some("me".to_owned()),
        };
        let linux = address_on("mailo", Host::Linux, &env).unwrap();
        assert_eq!(
            linux.endpoint,
            Endpoint::Socket("/run/user/1000/mailo/agent.sock".into())
        );
        assert_eq!(linux.lock, Path::new("/run/user/1000/mailo/agent.lock"));

        let mac = address_on("mailo", Host::Mac, &env).unwrap();
        assert_eq!(
            mac.endpoint,
            Endpoint::Socket("/var/folders/qw/T/mailo/agent.sock".into())
        );

        let windows = address_on("mailo", Host::Windows, &env).unwrap();
        assert_eq!(windows.endpoint, Endpoint::Pipe("mailo-me".to_owned()));
        assert_eq!(
            windows.lock,
            Path::new("C:/Users/me/AppData/Local/mailo/agent.lock")
        );
    }

    #[test]
    fn a_missing_runtime_directory_falls_back_to_one_that_exists() {
        let env = Environment {
            home: Some(os("/home/me")),
            ..Environment::default()
        };
        assert_eq!(
            address_on("mailo", Host::Linux, &env).unwrap().endpoint,
            Endpoint::Socket("/home/me/.cache/mailo/agent.sock".into())
        );
        assert_eq!(
            address_on("mailo", Host::Mac, &env).unwrap().endpoint,
            Endpoint::Socket("/home/me/Library/Caches/mailo/agent.sock".into())
        );
        for host in [Host::Linux, Host::Mac, Host::Windows] {
            assert!(
                matches!(
                    address_on("mailo", host, &Environment::default()),
                    Err(Error::NoRuntimeDir(_))
                ),
                "{host:?}"
            );
        }
    }

    #[test]
    fn a_relative_runtime_or_home_directory_is_ignored() {
        let given = mail_core::Environment {
            runtime_dir: Some(os("run")),
            home: Some(os("home")),
            tmpdir: Some(os("/tmp")),
            user: Some("me".to_owned()),
            ..mail_core::Environment::default()
        };
        let env = Environment::from(&given);
        assert_ne!(env.runtime_dir, Some(os("run")));
        assert_eq!(env.home, None);
        assert_eq!(env.tmpdir, Some(os("/tmp")));
        assert_eq!(env.user.as_deref(), Some("me"));
    }

    #[test]
    fn a_name_that_is_not_safe_in_a_path_is_refused() {
        let env = Environment::within(Path::new("/tmp/x"));
        for name in ["", "../x", "a/b", "a b", "naïve", "a.b"] {
            assert!(
                matches!(
                    address_on(name, Host::Linux, &env),
                    Err(Error::InvalidName(_))
                ),
                "{name:?}"
            );
        }
        assert!(address_on("mailo-watch-1a2b", Host::Linux, &env).is_ok());
    }

    #[test]
    fn a_socket_path_that_will_not_fit_is_refused_with_its_numbers() {
        let long = "x".repeat(100);
        let env = Environment {
            tmpdir: Some(os(&format!("/{long}"))),
            ..Environment::default()
        };
        match address_on("mailo", Host::Mac, &env) {
            Err(Error::PathTooLong { length, limit, .. }) => {
                assert_eq!(limit, 104);
                assert!(length > limit);
            }
            other => panic!("{other:?}"),
        }
    }
}
