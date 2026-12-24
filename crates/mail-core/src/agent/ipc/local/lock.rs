//! The one mechanism that makes "one agent per user" true: an advisory lock on a file.
//!
//! # Why a lock and not a look
//!
//! The obvious way to find out whether an agent is running is to look at its socket: is the file
//! there, and does anything answer on it? That is wrong under concurrency. A client that tidies
//! races every other client (between its failed connect and its `remove_file`, another agent can
//! bind, and the tidying client then deletes a working door), and two agents that each connect,
//! fail, remove and bind can interleave at every step, so the second unlinks the first's socket
//! and the first listens on an inode nothing can reach.
//!
//! An advisory lock is the answer instead of a hint: the kernel releases it when the holding
//! process dies, including under `SIGKILL` and a power cut, so a stale case needs no heuristic
//! and one `try_lock` decides the race.
//!
//! # Why the file is never deleted
//!
//! Unlinking a lock file reintroduces the race: a second process can hold the lock on the inode
//! being deleted while a third creates a fresh file at the same path and locks that. So the
//! file stays, empty, beside the socket.

use super::Error;
use std::path::Path;

/// Proof that this process is the agent.
///
/// Held for as long as the agent runs. Dropping it, or the process ending by any route at all,
/// releases the lock and lets the next one in.
#[derive(Debug)]
pub struct Held {
    file: std::fs::File,
}

impl Drop for Held {
    /// Unlocked by name, not left to the file closing: the lock belongs to the open file, and a
    /// child process being started at this moment holds a copy of it until its own program runs.
    fn drop(&mut self) {
        if let Err(why) = self.file.unlock() {
            log::warn!("the agent's lock was not released: {why}");
        }
    }
}

/// Take the lock, or report who has it.
///
/// Creates the parent directory, `0700` on Unix, because on the socket platforms the directory's
/// permissions are the whole of the authentication: an agent any local process could talk to
/// would be an agent any local process could use. A directory that already exists is trusted only
/// if this user owns it and it is not a symlink (see [`private_dir`]).
///
/// # Errors
///
/// Returns [`Error::AlreadyRunning`] when another process holds the lock, or the error of making
/// the directory or opening the file.
pub fn take(path: &Path) -> Result<Held, Error> {
    if let Some(parent) = path.parent() {
        private_dir(parent)?;
    }
    let file = open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Held { file }),
        Err(std::fs::TryLockError::WouldBlock) => Err(Error::AlreadyRunning),
        Err(std::fs::TryLockError::Error(e)) => Err(Error::at(path, e)),
    }
}

/// Open the lock file, creating it owner-only. On Unix a symlink at the path is refused rather
/// than followed, and a file this user does not own is not used.
#[cfg(unix)]
fn open(path: &Path) -> Result<std::fs::File, Error> {
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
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
fn open(path: &Path) -> Result<std::fs::File, Error> {
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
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
pub(super) fn private_dir(dir: &Path) -> Result<(), Error> {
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
pub(super) fn private_dir(dir: &Path) -> Result<(), Error> {
    // Windows inherits the ACL of `%LOCALAPPDATA%`, which is already per-user.
    std::fs::create_dir_all(dir).map_err(|e| Error::at(dir, e))
}

/// Make a socket owner-only, where the platform has such a notion.
///
/// Best effort on purpose: a filesystem that cannot express it should not stop the agent
/// starting. The directory is the authentication and is checked hard by [`private_dir`].
#[cfg(unix)]
pub(super) fn owner_only(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    #[expect(
        clippy::let_underscore_must_use,
        reason = "a second fence only: the socket's directory is already `0700` and ours, which is what keeps other users out, so a filesystem that will not take the mode loses nothing"
    )]
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
pub(super) fn owner_only(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::take;

    #[test]
    fn a_copy_of_the_file_does_not_hold_the_lock_past_its_holder() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = dir.path().join("agent").join("lock");
        let held = take(&path).expect("the lock is free");
        // What a child process has from the moment it is made until its program runs.
        let copy = held.file.try_clone().expect("a copy");
        drop(held);
        take(&path).expect("the lock went with its holder");
        drop(copy);
    }
}
