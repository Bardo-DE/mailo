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
