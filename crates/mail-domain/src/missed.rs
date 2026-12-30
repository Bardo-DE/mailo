//! What did not happen and the person would otherwise never know of, kept until they put it away.

/// What it was that did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Missed {
    /// A change asked of the server, undone here.
    Change,
    /// The server's copy of a sent message, which is kept on this computer instead.
    SentCopy,
    /// `count` forwards of rules not made for one reason.
    Forward { count: u64 },
    /// `count` replies of rules not made for one reason.
    Reply { count: u64 },
    /// `count` messages of `folder`, by its path, could not be read and were skipped.
    Unreadable { folder: String, count: u64 },
}
