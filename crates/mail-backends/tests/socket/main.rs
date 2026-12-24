//! The drive loop over real sockets and silent ones, and the protocol machines against servers
//! this repository did not write (`live_*`, ignored: `scripts/live-tests.sh` starts the servers).
//!
//! A file here is a module, so a test's name has its file's name as a prefix:
//! `cargo test -p mail-backends --test socket -- <file>::`.

mod drive;
mod live_imap;
mod live_pop3;
mod live_probe;
mod live_smtp;
