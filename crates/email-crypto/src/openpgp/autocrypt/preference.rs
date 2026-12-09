//! What a correspondent's Autocrypt header says about encrypting to them.

/// What an Autocrypt header's `prefer-encrypt` attribute says (Autocrypt Level 1, "The
/// Autocrypt Header").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
#[non_exhaustive]
pub enum PreferEncrypt {
    /// No `prefer-encrypt` attribute, or one with a value the specification does not define.
    #[default]
    NoPreference,
    /// `prefer-encrypt=mutual`: encrypt by default when both sides said so.
    Mutual,
}

impl std::fmt::Display for PreferEncrypt {
    /// The attribute's value as Autocrypt writes it: `nopreference` or `mutual`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            PreferEncrypt::NoPreference => "nopreference",
            PreferEncrypt::Mutual => "mutual",
        })
    }
}
