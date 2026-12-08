//! An invitation said in words: when it happens and how it repeats. Which calendar an event goes
//! into, and what an answer did to the event already stored, is `mail_accounts::calendar`'s.

pub mod when;

pub use when::{REPEATS_OTHERWISE, WhenSaid, repeats_words, say_when};
