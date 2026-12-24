//! Tests for the replay harness itself.
//!
//! Four session implementations will trust this to tell them whether they are correct. An
//! unverified harness that silently passes everything is worse than none, because it produces
//! four green suites that prove nothing.

use crate::common;

use common::replay;
use mail_proto::{IoNeed, IoReady, Machine, Progress, ProtoError, Refusal};

/// A deliberately simple protocol: greet, send one command, read one reply, finish.
#[derive(Default)]
struct Echo {
    step: u8,
    seen: Vec<u8>,
}

impl Machine for Echo {
    type Out = String;

    fn start(&mut self) -> Progress<String> {
        Progress::Need(vec![IoNeed::Read])
    }

    fn feed(&mut self, ready: IoReady) -> Progress<String> {
        match ready {
            IoReady::Interrupt => Progress::Need(vec![IoNeed::Write(b"DONE\r\n".to_vec())]),
            IoReady::Eof => Progress::Failed(ProtoError::UnexpectedEof),
            IoReady::TlsOpen | IoReady::Woke => Progress::Need(vec![IoNeed::Read]),
            IoReady::Bytes(bytes) => {
                self.seen.extend_from_slice(&bytes);
                // A complete line is a complete response; anything less needs another read.
                if !self.seen.ends_with(b"\r\n") {
                    return Progress::Need(vec![IoNeed::Read]);
                }
                let line = String::from_utf8_lossy(&self.seen).trim_end().to_owned();
                self.seen.clear();
                self.step += 1;
                match self.step {
                    1 => Progress::Need(vec![IoNeed::Write(b"HELLO\r\n".to_vec()), IoNeed::Read]),
                    _ if line.starts_with("ERR") => Progress::Failed(ProtoError::Refused {
                        kind: Refusal::Permanent,
                        text: line,
                    }),
                    _ => Progress::Done(line),
                }
            }
        }
    }
}

// --- the harness must REJECT these, or it proves nothing ------------------------------

fn must_reject(trace: &'static str, because: &str) {
    let result = std::panic::catch_unwind(|| replay(&mut Echo::default(), trace));
    assert!(
        result.is_err(),
        "the harness should have rejected this: {because}"
    );
}

/// `(name, trace, why the harness must refuse it)`.
const MUST_REJECT: &[(&str, &str, &str)] = &[
    (
        "a wrong expected write",
        concat!(
            "S: +OK server ready\n",
            "C: GOODBYE\n",
            "S: +OK done here\n",
            "DONE\n"
        ),
        "the machine writes HELLO, not GOODBYE",
    ),
    (
        "a trace that ends early",
        concat!("S: +OK server ready\n", "C: HELLO\n", "DONE\n"),
        "the machine still wants to read",
    ),
    (
        "a trace that runs past the end",
        concat!(
            "S: +OK server ready\n",
            "C: HELLO\n",
            "S: +OK done here\n",
            "S: extra\n",
            "DONE\n"
        ),
        "the machine finished before the trace did",
    ),
    (
        "expecting success from a failing machine",
        concat!(
            "S: +OK server ready\n",
            "C: HELLO\n",
            "S: ERR no\n",
            "DONE\n"
        ),
        "the machine failed but the trace said DONE",
    ),
    (
        "the wrong failure variant",
        concat!(
            "S: +OK server ready\n",
            "C: HELLO\n",
            "S: ERR no\n",
            "FAIL AuthRejected\n"
        ),
        "it failed with Refused, not AuthRejected",
    ),
    (
        "a trace without a terminator",
        concat!("S: +OK server ready\n", "C: HELLO\n"),
        "no DONE or FAIL line",
    ),
    (
        "an unknown directive",
        concat!("S: +OK\n", "WIGGLE\n", "DONE\n"),
        "WIGGLE is not a directive",
    ),
];

#[test]
fn the_harness_rejects_a_trace_that_proves_nothing() {
    for (name, trace, because) in MUST_REJECT {
        must_reject(trace, &format!("{name}: {because}"));
    }
}
