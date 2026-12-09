//! The watch's door.
//!
//! `mailo watch` holds connections open for as long as the process lives, and keeps a door that
//! the window and the command line can knock on ([`watching`]).
//!
//! # What is here, and what is not
//!
//! Where the door is, who is allowed to be behind it, and how a client starts one are all in
//! [`local`], which knows nothing about mail: deciding "is an agent already running" correctly
//! is a problem with exactly one right answer and several plausible wrong ones, and it is kept
//! apart from the conversation so that it is read by somebody looking for it.
//!
//! What is here besides is the conversation — [`wire`], and the two ends that speak it ([`client`], [`watching`]). Every conversation is one
//! request and one answer ([`door`]): nothing that knocks stays connected.
//!
//! # Why not a TCP port on loopback
//!
//! Because anything on the machine could connect to it, and this repository already knows what
//! that costs: `mail-core/src/runtime/loopback.rs` validates the OAuth `state` parameter precisely
//! because "a loopback listener is reachable by anything on the machine". A socket in a
//! directory only this user can read needs no such argument — the filesystem is the
//! authentication, which is why [`local`] makes that directory `0700`.
pub mod client;
pub mod door;
pub mod local;
pub mod watching;
pub mod wire;

/// What can go wrong talking through the watch's door.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum IpcError {
    /// The door could not be found, opened or trusted.
    #[error(transparent)]
    Door(#[from] local::Error),
    /// The question could not be written to the watch.
    #[error("the watch could not be reached: {0}")]
    Unreachable(#[source] std::io::Error),
    /// The answer stopped part way.
    #[error("the watch stopped mid-answer: {0}")]
    Interrupted(#[source] std::io::Error),
    /// The watch closed its door before it answered.
    #[error("the watch closed its door without an answer")]
    Unanswered,
    /// The two ends do not speak the same version, or the answer was not one.
    #[error(transparent)]
    Mismatch(#[from] wire::Mismatch),
    /// A message could not be written as JSON.
    #[error("a message could not be written: {0}")]
    Encode(#[from] serde_json::Error),
}
