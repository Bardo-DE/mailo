//! Every integration test of `email-headers`, in one binary.
//!
//! A file here is a module, so a test's name gains its file's name as a prefix:
//! `cargo test -p email-headers --test headers -- <file>::`.

mod authres;
mod list;
mod receipt;

/// A new `tests/*.rs` is a new binary, linking everything again: it belongs here as a module.
#[test]
fn every_integration_test_is_in_this_binary() {
    let tests = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let stray: Vec<String> = std::fs::read_dir(&tests)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
        .map(|path| path.display().to_string())
        .collect();
    assert!(
        stray.is_empty(),
        "move these into tests/headers/: {stray:?}"
    );
}
