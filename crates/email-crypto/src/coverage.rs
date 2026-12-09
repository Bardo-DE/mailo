//! How much of a message a signature covers, in both formats.

/// How much of a message a signature covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
#[non_exhaustive]
pub enum Coverage {
    /// The whole body.
    Whole,
    /// Only part of it: a signed part beside unsigned ones, such as a mailing list's footer or
    /// text around an inline signed block. The unsigned rest could say anything.
    Part,
}
