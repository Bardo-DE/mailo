//! One `mailo watch` per user, and a way for everything else to tell whether it is running.
//!
//! `mailo watch` is the session's sync process (`dist/mailo-watch.service`, started at login), and
//! it announces new mail and shows the unread count on the launcher. A second one — a person
//! typing `mailo watch` in a terminal while the unit runs — would announce every message twice,
//! so it is refused. The window asks the same question to decide whether it should show the
//! launcher count itself: with a watch running, the watch is the one voice, and it keeps the count
//! when the window closes (a dock forgets a count when its sender leaves the bus).
//!
//! The answer is an advisory lock on a file in a per-user directory ([`crate::lock`]), a kernel
//! fact that dies with the process.
//!
//! One per Profile, not one per user: a watch fetches the one store its Profile names, so a watch
//! over the default Profile's mail is no reason for `mailo --profile work` to leave its own
//! fetching to it. The default Profile's lock has the plain name ([`name_of`]), at a path every
//! version of mailo uses, so two watches over one Profile never run at once. mailo.app on macOS
//! holds the lock itself while it runs (`mail_app::background`), whatever windows it has.

use crate::Environment;
use crate::lock;
use mail_logic::profile::ProfileId;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::time::Instant;

/// The name the default Profile's watch lock lives under.
const NAME: &str = "mailo-watch";

/// How long a claim goes on asking for a lock that is held, and how often: [`running`] holds it
/// shared for an instant, which must not be taken for a watch.
const PATIENCE: Duration = Duration::from_millis(250);
const AGAIN: Duration = Duration::from_millis(10);

/// The name `profile`'s watch lives under: [`NAME`] for the default Profile, `NAME-<id>` for
/// another.
pub fn name_of(profile: &ProfileId) -> String {
    if profile.is_default() {
        NAME.to_owned()
    } else {
        format!("{NAME}-{}", profile.as_str())
    }
}

/// Proof that this process is the one watching. The lock stays held until the process ends,
/// which is what lets the next one in.
#[derive(Debug)]
pub struct Watching {
    _held: &'static lock::Held,
}

/// Why this process may not watch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Another `mailo watch` holds the lock.
    AlreadyWatching,
    /// The lock could not be taken for another reason.
    Failed(String),
}

/// Become this user's watch over `profile`'s mail, or say why not.
pub async fn claim(profile: &ProfileId, env: &Environment) -> Result<Watching, Refused> {
    let path = lock_path(profile, env).map_err(|e| Refused::Failed(e.to_string()))?;
    claim_at(&path).await
}

/// Become the watch whose lock is at `path`: [`claim`], for a test that keeps its own.
pub async fn claim_at(path: &Path) -> Result<Watching, Refused> {
    let deadline = Instant::now() + PATIENCE;
    loop {
        match lock::take(path) {
            Ok(held) => {
                // Leaked, so that the lock lives as long as the process.
                return Ok(Watching {
                    _held: Box::leak(Box::new(held)),
                });
            }
            Err(lock::Error::Taken) if Instant::now() < deadline => {
                tokio::time::sleep(AGAIN).await;
            }
            Err(lock::Error::Taken) => return Err(Refused::AlreadyWatching),
            Err(other) => return Err(Refused::Failed(other.to_string())),
        }
    }
}

/// Whether a watch over `profile`'s mail is running now, for this user. Creates nothing.
///
/// A look that cannot tell (no directory to look in, a lock file that cannot be opened or is not
/// this user's) says not running, and logs why at debug. For reporting and for choosing who
/// schedules, never for deciding whether to watch: [`claim`] is that decision, in one step.
pub fn running(profile: &ProfileId, env: &Environment) -> bool {
    let looked = match lock_path(profile, env) {
        Ok(path) => lock::is_taken(&path).map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    };
    match looked {
        Ok(taken) => taken,
        Err(why) => {
            log::debug!("cannot tell whether a mailo watch is running: {why}");
            false
        }
    }
}

/// Which platform's rules to apply: a value rather than a `cfg!`, so that every branch is
/// reachable from a test on any machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Host {
    Linux,
    Mac,
    Windows,
}

/// Which platform this build is for.
const fn here() -> Host {
    if cfg!(target_os = "macos") {
        Host::Mac
    } else if cfg!(windows) {
        Host::Windows
    } else {
        Host::Linux
    }
}

/// The directories the lock may go in, each missing on some real system.
#[derive(Debug, Default, Clone)]
struct Dirs {
    /// `XDG_RUNTIME_DIR`. Linux: tmpfs, `0700`, emptied when the session ends.
    runtime_dir: Option<OsString>,
    /// `TMPDIR` on Unix, `TEMP` on Windows. On macOS this is per-user and private
    /// (`/var/folders/...`), the closest thing that platform has to a runtime directory.
    tmpdir: Option<OsString>,
    /// `HOME`, or `USERPROFILE` on Windows.
    home: Option<OsString>,
    /// `LOCALAPPDATA`. Windows only.
    local_app_data: Option<OsString>,
}

impl From<&Environment> for Dirs {
    /// What the program was started with. A runtime or home directory that is not an absolute
    /// path is ignored, as the XDG rules say.
    fn from(given: &Environment) -> Self {
        let absolute = |value: &Option<OsString>| {
            value
                .as_ref()
                .filter(|value| Path::new(value).is_absolute())
                .cloned()
        };
        Self {
            runtime_dir: absolute(&given.runtime_dir),
            tmpdir: given.tmpdir.clone(),
            home: absolute(&given.home),
            local_app_data: given.local_app_data.clone(),
        }
    }
}

/// This user's runtime directory found by who they are, for a session that never set
/// `XDG_RUNTIME_DIR` (an ssh login without a session manager is the usual one).
///
/// `/run/user/<uid>` is where the login manager makes it, so it is used when it is a directory
/// this user owns. Without it the lock falls back to `$HOME/.cache`.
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

/// Why there is no path for a lock.
#[derive(Debug, thiserror::Error)]
enum NoPath {
    #[error("{0:?} is not a usable watch name: ASCII letters, digits and '-' only")]
    InvalidName(String),
    #[error("nowhere to put the watch's lock: {0}")]
    NoRuntimeDir(&'static str),
}

/// Where the lock of `profile`'s watch is on this machine.
fn lock_path(profile: &ProfileId, env: &Environment) -> Result<PathBuf, NoPath> {
    let mut dirs = Dirs::from(env);
    dirs.runtime_dir = dirs.runtime_dir.or_else(runtime_dir_by_uid);
    path_on(&name_of(profile), here(), &dirs)
}

/// Where the lock called `name` goes on `host`, given the directories there are.
///
/// The order within each platform is "the right directory, then one that always exists": a login
/// shell over ssh often has no `XDG_RUNTIME_DIR`. Every version of mailo must agree on this path,
/// or two of them would watch at once.
fn path_on(name: &str, host: Host, dirs: &Dirs) -> Result<PathBuf, NoPath> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        // Refused rather than escaped: the name reaches a filesystem path.
        return Err(NoPath::InvalidName(name.to_owned()));
    }
    let given = |dir: &Option<OsString>| dir.as_ref().map(PathBuf::from);
    let in_home = |under: &str| given(&dirs.home).map(|home| home.join(under));
    let dir = match host {
        Host::Windows => given(&dirs.local_app_data)
            .or_else(|| given(&dirs.tmpdir))
            .ok_or(NoPath::NoRuntimeDir("neither LOCALAPPDATA nor TEMP is set"))?,
        Host::Linux => given(&dirs.runtime_dir)
            .or_else(|| in_home(".cache"))
            .ok_or(NoPath::NoRuntimeDir(
                "neither XDG_RUNTIME_DIR nor HOME is set",
            ))?,
        // macOS has no XDG_RUNTIME_DIR. Its `TMPDIR` is per-user and private, which is the
        // property that matters.
        Host::Mac => given(&dirs.tmpdir)
            .or_else(|| in_home("Library/Caches"))
            .ok_or(NoPath::NoRuntimeDir("neither TMPDIR nor HOME is set"))?,
    };
    Ok(dir.join(name).join("agent.lock"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(text: &str) -> OsString {
        OsString::from(text)
    }

    #[test]
    fn the_default_profile_keeps_the_plain_name_and_each_other_has_its_own() {
        assert_eq!(name_of(&ProfileId::default()), "mailo-watch");
        let work = ProfileId::try_from("1a2b3c4d".to_owned()).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(name_of(&work), "mailo-watch-1a2b3c4d");
    }

    #[test]
    fn where_each_platform_puts_its_lock() {
        let dirs = Dirs {
            runtime_dir: Some(os("/run/user/1000")),
            tmpdir: Some(os("/var/folders/qw/T")),
            home: Some(os("/home/me")),
            local_app_data: Some(os("C:/Users/me/AppData/Local")),
        };
        for (host, expected) in [
            (Host::Linux, "/run/user/1000/mailo/agent.lock"),
            (Host::Mac, "/var/folders/qw/T/mailo/agent.lock"),
            (Host::Windows, "C:/Users/me/AppData/Local/mailo/agent.lock"),
        ] {
            let path = path_on("mailo", host, &dirs).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(path, Path::new(expected), "{host:?}");
        }
    }

    #[test]
    fn a_missing_runtime_directory_falls_back_to_one_that_exists() {
        let dirs = Dirs {
            home: Some(os("/home/me")),
            ..Dirs::default()
        };
        let temp = Dirs {
            tmpdir: Some(os("C:/Temp")),
            ..Dirs::default()
        };
        for (host, dirs, expected) in [
            (Host::Linux, &dirs, "/home/me/.cache/mailo/agent.lock"),
            (Host::Mac, &dirs, "/home/me/Library/Caches/mailo/agent.lock"),
            (Host::Windows, &temp, "C:/Temp/mailo/agent.lock"),
        ] {
            let path = path_on("mailo", host, dirs).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(path, Path::new(expected), "{host:?}");
        }
        for host in [Host::Linux, Host::Mac, Host::Windows] {
            assert!(
                matches!(
                    path_on("mailo", host, &Dirs::default()),
                    Err(NoPath::NoRuntimeDir(_))
                ),
                "{host:?}"
            );
        }
    }

    #[test]
    fn a_relative_runtime_or_home_directory_is_ignored() {
        let dirs = Dirs::from(&Environment {
            runtime_dir: Some(os("run")),
            home: Some(os("home")),
            tmpdir: Some(os("/tmp")),
            ..Environment::default()
        });
        assert_eq!(dirs.runtime_dir, None);
        assert_eq!(dirs.home, None);
        assert_eq!(dirs.tmpdir, Some(os("/tmp")));
    }

    #[test]
    fn a_name_that_is_not_safe_in_a_path_is_refused() {
        let dirs = Dirs {
            runtime_dir: Some(os("/tmp/x")),
            ..Dirs::default()
        };
        for name in ["", "../x", "a/b", "a b", "naïve", "a.b"] {
            assert!(
                matches!(
                    path_on(name, Host::Linux, &dirs),
                    Err(NoPath::InvalidName(_))
                ),
                "{name:?}"
            );
        }
        assert!(path_on("mailo-watch-1a2b", Host::Linux, &dirs).is_ok());
    }

    #[test]
    fn running_is_true_while_the_lock_is_held_and_looking_creates_nothing() {
        // Every directory a platform may use is a scratch one, never the person's.
        let scratch = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let dir = Some(scratch.path().as_os_str().to_owned());
        let env = Environment {
            runtime_dir: dir.clone(),
            tmpdir: dir.clone(),
            local_app_data: dir,
            ..Environment::default()
        };
        let profile = ProfileId::default();
        let path = lock_path(&profile, &env).unwrap_or_else(|e| panic!("{e}"));
        assert!(path.starts_with(scratch.path()));

        assert!(!running(&profile, &env));
        assert!(
            !path.parent().is_some_and(Path::exists),
            "looking creates nothing"
        );
        let held = lock::take(&path).unwrap_or_else(|e| panic!("{e}"));
        assert!(running(&profile, &env));
        drop(held);
        assert!(!running(&profile, &env));
    }

    #[tokio::test(start_paused = true)]
    async fn a_second_claim_is_refused_while_the_first_is_held() {
        let scratch = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let path = scratch.path().join("watch").join("agent.lock");
        let _first = claim_at(&path).await.unwrap_or_else(|e| panic!("{e:?}"));
        assert!(matches!(
            claim_at(&path).await,
            Err(Refused::AlreadyWatching)
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn a_claim_made_while_someone_looks_succeeds_once_they_let_go() {
        let scratch = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let path = scratch.path().join("watch").join("agent.lock");
        drop(lock::take(&path).unwrap_or_else(|e| panic!("{e}")));
        let looker = std::fs::File::open(&path).unwrap_or_else(|e| panic!("{e}"));
        looker.try_lock_shared().unwrap_or_else(|e| panic!("{e}"));
        let (claimed, ()) = tokio::join!(claim_at(&path), async {
            tokio::time::sleep(PATIENCE / 2).await;
            looker.unlock().unwrap_or_else(|e| panic!("{e}"));
        });
        assert!(claimed.is_ok(), "{claimed:?}");
    }
}
