//! A client starts no thread of its own: its work is tasks on the runtime it is handed, which end
//! with it. This binary holds one test, so a `mailo-*` thread of the process would be a client's.
//!
//! Threads are read by name from `/proc/self/task`, which only Linux has; CI runs it there.
#![cfg(target_os = "linux")]

use mail_core::client::testing::{seed, shared_runtime};
use mail_core::client::{Client, ClientConfig};
use std::time::Duration;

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
fn a_client_starts_no_thread_of_its_own() {
    assert_eq!(mailo_threads(), Vec::<String>::new(), "before");
    let (_dir, store) = shared_runtime().block_on(seed::open());
    let client = Client::open(store.into(), ClientConfig::new(shared_runtime()));
    // A thread takes its name once it runs, so a moment is given for one to show.
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(mailo_threads(), Vec::<String>::new(), "while open");
    drop(client);
    assert_eq!(mailo_threads(), Vec::<String>::new(), "after the drop");
}
