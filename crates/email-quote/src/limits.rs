/// How much of an untrusted input this crate reads before it gives up and finds no quote.
///
/// Finding a quote is best-effort and `None` is always a safe answer (nothing is folded), so
/// there is no error to return: an input past a limit has no tail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Limits {
    /// The most bytes of text or markup read. Default 16 MiB.
    pub max_input: usize,
    /// The deepest element nesting the markup reader follows. Default 256. The reader recurses
    /// with it.
    pub max_depth: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_input: 16 * 1024 * 1024,
            max_depth: 256,
        }
    }
}
