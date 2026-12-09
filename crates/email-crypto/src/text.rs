//! `Serialize` and `Deserialize` for the types that are written as one piece of text.

/// `Serialize` as the type's `Display` and `Deserialize` through its `FromStr`, so the stored
/// form is the text a person would read and the type's own checks decide what is accepted.
macro_rules! serde_as_text {
    ($ty:ty) => {
        impl serde::Serialize for $ty {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }

        impl<'de> serde::Deserialize<'de> for $ty {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<$ty, D::Error> {
                let text = <String as serde::Deserialize>::deserialize(deserializer)?;
                text.parse::<$ty>().map_err(serde::de::Error::custom)
            }
        }
    };
}

pub(crate) use serde_as_text;
