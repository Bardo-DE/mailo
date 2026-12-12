//! Writing a file so that a crash leaves the old one or the new one, never half of either.

use atomic_write_file::AtomicWriteFile;
use std::io::Write as _;
use std::path::Path;

/// Write `bytes` to `path` through a temporary file beside it, synced, and a rename, with the
/// directory synced after (`atomic-write-file`); a failure leaves `path` as it was and no
/// temporary behind.
///
/// `mode` is the Unix permission the file has, set before any byte is written so a secret is
/// never readable even for a moment; `None` leaves what the umask gives a new file (an existing
/// file keeps its own), and it means nothing off Unix.
pub fn write_atomic(path: &Path, bytes: &[u8], mode: Option<u32>) -> std::io::Result<()> {
    let mut file = AtomicWriteFile::open(path)?;
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt as _;
        file.set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    // No permission bits to set off Unix.
    let _ = mode;
    file.write_all(bytes)?;
    file.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_replaced_whole_and_no_temporary_is_left() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kept.json");
        write_atomic(&path, b"one", None).unwrap();
        write_atomic(&path, b"two", None).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_mode_is_the_files_from_its_first_byte() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret");
        write_atomic(&path, b"x", Some(0o600)).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
