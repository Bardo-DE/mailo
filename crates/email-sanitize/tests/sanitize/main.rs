//! Every integration test of `email-sanitize`, in one binary.
//!
//! Each file here is a module, so a test's name gains its file's name as a prefix:
//! `cargo test -p email-sanitize --test sanitize -- <file>::`.

mod support;

mod adversarial;
mod builder;
mod limits;
mod policy;
mod threads;
mod unrendered;

/// A new `tests/*.rs` is a new binary, linking everything again: it belongs here as a module.
#[test]
fn every_integration_test_is_in_this_binary() {
    let tests = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut stray: Vec<String> = std::fs::read_dir(&tests)
        .expect("the tests directory")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| {
            if path.is_dir() {
                path.join("main.rs").exists()
                    && path.file_name().is_some_and(|name| name != "sanitize")
            } else {
                path.extension().is_some_and(|ext| ext == "rs")
            }
        })
        .map(|path| path.display().to_string())
        .collect();
    stray.sort();
    assert!(
        stray.is_empty(),
        "a test binary of its own; fold it into tests/sanitize/ as a module: {stray:?}"
    );
}
