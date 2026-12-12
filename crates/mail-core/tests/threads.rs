//! A client's threads end with the client: the last clone dropped leaves none of its `mailo-*`
//! threads behind. This binary holds one test, so every `mailo-*` thread of the process is a
//! client's.
//!
//! Threads are read by name from `/proc/self/task`, which only Linux has; CI runs it there.
#![cfg(target_os = "linux")]

use mail_core::client::testing::{seed, shared_runtime};
use mail_core::client::{Client, ClientConfig};
use std::time::{Duration, Instant};

/// The names of this process's live threads that start with `mailo-`.
fn mailo_threads() -> Vec<String> {
    std::fs::read_dir("/proc/self/task")
        .expect("the process lists its threads")
        .filter_map(|task| std::fs::read_to_string(task.ok()?.path().join("comm")).ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| name.starts_with("mailo-"))
        .collect()
}

#[test]
fn a_dropped_client_leaves_no_thread_behind() {
    assert_eq!(mailo_threads(), Vec::<String>::new(), "before");
    let (_dir, store) = shared_runtime().block_on(seed::open());
    let client = Client::open(store.into(), ClientConfig::new(shared_runtime()));
    // A thread takes its name once it runs, so the names show a moment after `open`.
    until(|| !mailo_threads().is_empty());
    assert!(!mailo_threads().is_empty(), "an open client has threads");
    drop(client);
    until(|| mailo_threads().is_empty());
    assert_eq!(mailo_threads(), Vec::<String>::new(), "after the drop");
}

/// Wait up to five seconds for `done`.
fn until(done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
}
