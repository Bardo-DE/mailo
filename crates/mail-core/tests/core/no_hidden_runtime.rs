//! The libraries start no runtime and read no environment.
//!
//! `scripts/check-source.sh` holds the same line for the gate; this is the copy a plain
//! `cargo test -p mail-core` runs. The application owns the one tokio runtime (`mail_os::process`); `mail-core`, the crates below it and `mail-store` give back futures, and `mail-core` is
//! handed the environment ([`mail_core::Environment`]) instead of reading it.

use crate::support::sources;
use std::path::Path;

/// `file:line: text` for each code line of the library crate `krate` that holds one of `needles`:
/// comments are not code, a file's tests begin at its `#[cfg(test)]`, and the test doubles
/// (`testing.rs`, `testing/`, built only by the `testing` feature) are tests. `except` names files,
/// or directories whose files are all left out.
fn found(krate: &str, needles: &[&str], except: &[&str]) -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join(krate)
        .join("src");
    let mut files = Vec::new();
    sources(&root, &mut files);
    let mut out = Vec::new();
    for file in files {
        let shown = file
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if shown.ends_with("testing.rs") || shown.split('/').any(|part| part == "testing") {
            continue;
        }
        if except
            .iter()
            .any(|left| shown == *left || shown.starts_with(&format!("{left}/")))
        {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        for (n, line) in text.lines().enumerate() {
            // A test module, or a file that is one: what a test does to drive itself is its own.
            if line.starts_with("#[cfg(test)]") || line.starts_with("#![cfg(test)]") {
                break;
            }
            if line.trim_start().starts_with("//") {
                continue;
            }
            if needles.iter().any(|needle| line.contains(needle)) {
                out.push(format!("{krate}/src/{shown}:{}: {}", n + 1, line.trim()));
            }
        }
    }
    out
}

/// The layers of mail-core folded in from crates of their own, which the rules on mail-core's own
/// code do not hold: the client comes under them with its rewrite (W4), the drivers when the
/// environment and their errors are handed down (W6, W7). `scripts/check-source.sh`'s CORE_OWN.
const FOLDED: [&str; 2] = ["client", "runtime"];

#[test]
fn no_library_builds_or_blocks_on_a_runtime_of_its_own() {
    let runtime = [
        "new_current_thread",
        "new_multi_thread",
        "Runtime::new(",
        "OnceLock<tokio::runtime::Runtime>",
    ];
    let mut hits = Vec::new();
    for krate in [
        "mail-core",
        "mail-backends",
        "mail-auth",
        "mail-net",
        "mail-store",
    ] {
        hits.extend(found(krate, &runtime, &[]));
    }
    hits.extend(found("mail-core", &["block_on("], &FOLDED));
    hits.extend(found("mail-backends", &["block_on("], &[]));
    assert!(
        hits.is_empty(),
        "a library waits on a future itself instead of returning it; the application's edge \
         (crates/mail-os/src/process.rs) is where that is done:\n{}",
        hits.join("\n")
    );
}

#[test]
fn mail_core_reads_no_environment_variable() {
    let reads = ["env::var(", "env::var_os(", "env::current_exe("];
    let mut hits = found(
        "mail-core",
        &reads,
        // The notification adapter relaunches the program that showed the notification.
        &["agent/notify/desktop.rs", FOLDED[0], FOLDED[1]],
    );
    hits.extend(found("mail-backends", &reads, &[]));
    assert!(
        hits.is_empty(),
        "mail-core is handed an Environment (mail_core::Environment) and reads none:\n{}",
        hits.join("\n")
    );
}
