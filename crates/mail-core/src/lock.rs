//! Advisory locks on files: what makes "one watch per user" true, keeps a Profile that is in use
//! from being removed, and keeps two edits of the Profile registry apart.
//!
//! # Why a lock
//!
//! The kernel releases an advisory lock when the holding process dies, including under `SIGKILL`
//! and a power cut, so there is no stale case to guess about and one `try_lock` decides the race.
//!
//! # Why the file is never deleted
//!
//! Unlinking a lock file reintroduces the race: a second process can hold the lock on the inode
//! being deleted while a third creates a fresh file at the same path and locks that. So the
//! file stays, empty.

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};

/// Why the lock could not be taken or looked at.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    /// Another holder has the lock.
    #[error("the lock is held")]
    Taken,
    /// A file or directory would not cooperate.
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The directory or file is not this user's alone: it belongs to someone else, is a
    /// symlink, or is not what it should be.
    /// Asked of Unix alone: on Windows the folder's inherited access list is the person's own.
    #[cfg(unix)]
    #[error("{} is not a private directory or file of this user, so it was not used", .0.display())]
    Unsafe(PathBuf),
}

impl Error {
    fn at(path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }
}

/// The lock, held until this is dropped or the process ends by any route at all.
#[derive(Debug)]
pub(crate) struct Held {
    file: File,
}

impl Drop for Held {
    /// Unlocked by name, not left to the file closing: the lock belongs to the open file, and a
    /// child process being started at this moment holds a copy of it until its own program runs.
    fn drop(&mut self) {
        if let Err(why) = self.file.unlock() {
            log::warn!("a lock was not released: {why}");
        }
    }
}

/// Take the lock at `path`, or report that it is [`Error::Taken`].
///
/// Creates the parent directory, `0700` on Unix, and the file. A directory that already exists is
/// trusted only if this user owns it and it is not a symlink (see [`private_dir`]).
pub(crate) fn take(path: &Path) -> Result<Held, Error> {
    if let Some(parent) = path.parent() {
        private_dir(parent)?;
    }
    let file = open(path, true)?;
    let tried = file.try_lock();
    held(path, file, tried)
}

/// Hold the lock at `path` shared, with any number of others, or report that it is
/// [`Error::Taken`] by one holding it alone. Never waits.
///
/// Like [`exclude`] and [`wait`], for a lock in mailo's data folder: the folder is made and not
/// judged, since its owner may have put it elsewhere by a link; the file is judged as [`take`]'s
/// is.
pub(crate) fn share(path: &Path) -> Result<Held, Error> {
    let file = in_data(path)?;
    let tried = file.try_lock_shared();
    held(path, file, tried)
}

/// Hold the lock at `path` alone, or report that it is [`Error::Taken`]. Never waits.
pub(crate) fn exclude(path: &Path) -> Result<Held, Error> {
    let file = in_data(path)?;
    let tried = file.try_lock();
    held(path, file, tried)
}

/// Hold the lock at `path` alone, waiting for whoever has it.
pub(crate) fn wait(path: &Path) -> Result<Held, Error> {
    let file = in_data(path)?;
    file.lock().map_err(|e| Error::at(path, e))?;
    Ok(Held { file })
}

fn in_data(path: &Path) -> Result<File, Error> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| Error::at(parent, e))?;
    }
    open(path, true)
}

fn held(path: &Path, file: File, tried: Result<(), TryLockError>) -> Result<Held, Error> {
    match tried {
        Ok(()) => Ok(Held { file }),
        Err(TryLockError::WouldBlock) => Err(Error::Taken),
        Err(TryLockError::Error(e)) => Err(Error::at(path, e)),
    }
}

/// Whether someone holds the lock at `path` exclusively. Nothing is created, and no file is no
/// holder.
///
/// Asked by taking the lock shared and letting it go at once, so that two asking at the same
/// moment do not take each other for a holder.
pub(crate) fn is_taken(path: &Path) -> Result<bool, Error> {
    let file = match open(path, false) {
        Ok(file) => file,
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            return Ok(false);
        }
        Err(other) => return Err(other),
    };
    match file.try_lock_shared() {
        Ok(()) => {
            drop(Held { file });
            Ok(false)
        }
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(Error::at(path, e)),
    }
}

/// Open the lock file, making it owner-only if `create` and it is not there. On Unix a symlink at
/// the path is refused rather than followed, and a file this user does not own is not used.
#[cfg(unix)]
fn open(path: &Path, create: bool) -> Result<File, Error> {
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
    let file = std::fs::OpenOptions::new()
        .create(create)
        .truncate(false)
        .read(true)
        .write(create)
        .mode(0o600)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits().cast_signed())
        .open(path)
        .map_err(|e| Error::at(path, e))?;
    let meta = file.metadata().map_err(|e| Error::at(path, e))?;
    if meta.uid() != rustix::process::geteuid().as_raw() {
        return Err(Error::Unsafe(path.to_path_buf()));
    }
    Ok(file)
}

#[cfg(not(unix))]
fn open(path: &Path, create: bool) -> Result<File, Error> {
    std::fs::OpenOptions::new()
        .create(create)
        .truncate(false)
        .read(true)
        .write(create)
        .open(path)
        .map_err(|e| Error::at(path, e))
}

/// Make `dir` exist as a directory only this user can enter, or say why it cannot be trusted.
///
/// Created `0700` from the start, so there is no moment it is wider. One that already exists must
/// be a real directory, not a symlink, owned by this user: a directory somebody else made is
/// somebody else's, whatever its mode says now. One this user owns that is looser than `0700` is
/// tightened.
#[cfg(unix)]
fn private_dir(dir: &Path) -> Result<(), Error> {
    use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| Error::at(dir, e))?;
    let meta = std::fs::symlink_metadata(dir).map_err(|e| Error::at(dir, e))?;
    if !meta.is_dir() || meta.uid() != rustix::process::geteuid().as_raw() {
        return Err(Error::Unsafe(dir.to_path_buf()));
    }
    if meta.mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| Error::at(dir, e))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn private_dir(dir: &Path) -> Result<(), Error> {
    // Windows inherits the ACL of `%LOCALAPPDATA%`, which is already per-user.
    std::fs::create_dir_all(dir).map_err(|e| Error::at(dir, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lock_in(dir: &Path) -> PathBuf {
        dir.join("watch").join("agent.lock")
    }

    #[test]
    fn the_lock_goes_with_its_holder_and_its_file_stays() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = lock_in(dir.path());
        let held = take(&path).expect("the lock is free");
        assert!(matches!(take(&path), Err(Error::Taken)));
        drop(held);
        assert!(
            path.exists(),
            "unlinking the file would reintroduce the race"
        );
        take(&path).expect("a leftover lock file locks nobody out");
    }

    #[test]
    fn a_copy_of_the_file_does_not_hold_the_lock_past_its_holder() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = lock_in(dir.path());
        let held = take(&path).expect("the lock is free");
        // What a child process has from the moment it is made until its program runs.
        let copy = held.file.try_clone().expect("a copy");
        drop(held);
        take(&path).expect("the lock went with its holder");
        drop(copy);
    }

    #[cfg(unix)]
    mod trusted {
        use super::*;
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        fn mode(path: &Path) -> u32 {
            std::fs::metadata(path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777
        }

        #[test]
        fn the_directory_is_made_for_this_user_alone_and_a_loose_one_is_tightened() {
            let dir = tempfile::tempdir().expect("a directory");
            let path = lock_in(dir.path());
            let home = path.parent().expect("a parent");
            drop(take(&path).expect("the lock is free"));
            assert_eq!(mode(home), 0o700);
            std::fs::set_permissions(home, std::fs::Permissions::from_mode(0o755))
                .expect("loosened");
            drop(take(&path).expect("the lock is free"));
            assert_eq!(mode(home), 0o700);
        }

        #[test]
        fn a_symlinked_directory_is_refused() {
            let dir = tempfile::tempdir().expect("a directory");
            let elsewhere = tempfile::tempdir().expect("a directory");
            let path = lock_in(dir.path());
            symlink(elsewhere.path(), path.parent().expect("a parent")).expect("a link");
            assert!(matches!(take(&path), Err(Error::Unsafe(_))));
        }

        #[test]
        fn a_symlinked_lock_file_is_not_followed() {
            let dir = tempfile::tempdir().expect("a directory");
            let elsewhere = tempfile::tempdir().expect("a directory");
            let path = lock_in(dir.path());
            std::fs::create_dir(path.parent().expect("a parent")).expect("made");
            let target = elsewhere.path().join("target");
            symlink(&target, &path).expect("a link");
            assert!(matches!(take(&path), Err(Error::Io { .. })));
            assert!(matches!(is_taken(&path), Err(Error::Io { .. })));
            assert!(!target.exists(), "nothing was created through the link");
        }
    }

    /// The holder of the killed-process test: does nothing unless that test starts this binary
    /// again with the lock's path in its environment.
    #[test]
    fn the_holder_a_second_process_runs() {
        let Some(path) = std::env::var_os("MAILO_TEST_LOCK") else {
            return;
        };
        let _held = take(Path::new(&path)).expect("the lock is free");
        // Until killed.
        loop {
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
    }

    /// Kills and reaps its child when it goes out of scope, however the test ends.
    struct KillOnDrop(std::process::Child);

    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the process may have exited already"
            )]
            let _ = self.0.kill();
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the process may have exited already"
            )]
            let _ = self.0.wait();
        }
    }

    #[test]
    fn another_process_holds_the_lock_until_it_is_killed() {
        // The claim the design rests on: the kernel releases an advisory lock with the process,
        // under `SIGKILL`, where no destructor runs.
        let dir = tempfile::tempdir().expect("a directory");
        let path = lock_in(dir.path());
        let mut holder = KillOnDrop(
            std::process::Command::new(std::env::current_exe().expect("this binary"))
                .args(["--exact", "lock::tests::the_holder_a_second_process_runs"])
                .env("MAILO_TEST_LOCK", &path)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("the holder starts"),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !is_taken(&path).expect("the lock can be looked at") {
            assert!(std::time::Instant::now() < deadline, "nobody took the lock");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(matches!(take(&path), Err(Error::Taken)));
        holder.0.kill().expect("killed");
        holder.0.wait().expect("reaped");
        take(&path).expect("the dead holder's lock went with its process");
    }
}
