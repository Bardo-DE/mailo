use crate::{Error, Limit, Result};

/// How much of an untrusted input this crate reads before refusing it.
///
/// The defaults are generous for real mail and cheap to hold against a hostile sender.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Limits {
    /// The most bytes of markup one call reads. Default 16 MiB.
    pub max_input: usize,
    /// The deepest element nesting one call accepts, as the HTML parser would build it (counted
    /// from the start and end tags, with a table counted twice for the body it implies).
    /// Default 256. The DOM an HTML parser builds, and the serializer that writes it back,
    /// recurse with this depth.
    pub max_depth: usize,
    /// The deepest nesting of brackets and functions one run of CSS may have before the
    /// declaration or rule holding it is dropped. Default 64. The CSS scrub is the only
    /// recursive walk in this crate; this keeps its stack small.
    pub max_css_depth: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_input: 16 * 1024 * 1024,
            max_depth: 256,
            max_css_depth: 64,
        }
    }
}

impl Limits {
    /// Refuse markup of `len` bytes past [`max_input`](Limits::max_input).
    pub(crate) fn check_input(&self, len: usize) -> Result<()> {
        if len > self.max_input {
            return Err(Error::limit(Limit::Input));
        }
        Ok(())
    }
}
