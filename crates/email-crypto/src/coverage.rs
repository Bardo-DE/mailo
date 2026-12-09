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

impl std::fmt::Display for Coverage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Coverage::Whole => "the whole message",
            Coverage::Part => "only part of the message",
        })
    }
}

/// The words a verdict adds when the signature covers only part of the message.
#[cfg(any(feature = "openpgp", feature = "smime"))]
pub(crate) fn covering(coverage: Coverage) -> &'static str {
    match coverage {
        Coverage::Whole => "",
        Coverage::Part => ", covering only part of the message",
    }
}
