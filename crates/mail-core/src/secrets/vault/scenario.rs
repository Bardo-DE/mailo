//! A directory of plain files standing in for the keyring, in debug builds only.
//!
//! `dev/scenarios` runs the real `mailo watch` on a private bus with no Secret Service on it, and
//! must never reach the person's keyring; `MAILO_TEST_SECRETS_DIR` names a scratch directory and
//! each secret is a file in it. Compiled out of a release build, like the shell's `--fake-ddc`: a
//! binary a person installs has no way to keep a password in a file.

use std::path::{Path, PathBuf};

/// `MAILO_TEST_SECRETS_DIR` when it is set. Otherwise, under a test harness, a directory of this
/// process's own: a test never reaches the person's keyring, whether or not it thought to ask for
/// a store of its own. `MAILO_ALLOW_REAL_KEYRING` lets the live tests (`scripts/live-tests.sh`),
/// which are run deliberately, reach it.
pub(super) fn dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("MAILO_TEST_SECRETS_DIR") {
        return Some(PathBuf::from(dir));
    }
    if std::env::var_os("MAILO_ALLOW_REAL_KEYRING").is_some() || !under_test() {
        return None;
    }
    static SCRATCH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let dir = SCRATCH.get_or_init(|| {
        std::env::temp_dir().join(format!("mailo-test-secrets-{}", std::process::id()))
    });
    // No scratch directory means no seam: the platform keyring is used, as outside tests.
    std::fs::create_dir_all(dir).ok()?;
    Some(dir.clone())
}

/// This crate's own unit tests, or an executable in a cargo `deps` directory: where cargo puts
/// every test and bench binary, and never the `mailo` that is run or installed.
fn under_test() -> bool {
    cfg!(test)
        // An executable path that cannot be read is not a test's.
        || std::env::current_exe().ok().is_some_and(|exe| {
            exe.parent()
                .and_then(Path::file_name)
                .is_some_and(|dir| dir == "deps")
        })
}

fn file(dir: &Path, service: &str, user: &str) -> PathBuf {
    dir.join(format!("{service}_{user}").replace([':', '#', '/'], "_"))
}

pub(super) fn read(dir: &Path, service: &str, user: &str) -> std::io::Result<Option<String>> {
    match std::fs::read_to_string(file(dir, service, user)) {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub(super) fn write(dir: &Path, service: &str, user: &str, value: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(file(dir, service, user), value)
}

pub(super) fn delete(dir: &Path, service: &str, user: &str) -> std::io::Result<()> {
    match std::fs::remove_file(file(dir, service, user)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
