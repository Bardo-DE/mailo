//! Which servers an address has, and which provider an account is on: decisions over the provider
//! table (`mail_domain::providers`) and over what a lookup heard. Pure: no runtime, no socket, no
//! clock.
//!
//! [`known`] is what the address alone proves. For any other, [`search`] says what to ask and,
//! once it has heard enough, which servers the address has; asking is `mail-core`'s. [`settle`]
//! reads that result beside the domain's JMAP session, for both front-ends alike.

mod document;
mod found;
mod host;
mod offer;
pub mod provider;
mod records;
mod search;
mod servers;
mod table;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use found::{Failed, Found, Gap, Source, Standing};
pub use offer::{Looked, settle, typed_domain};
pub use records::{Mx, Srv};
pub use search::{Answer, Answers, Page, Question, Silence, Step, search};
pub use table::{PersonalMicrosoft, claimed_by, known, microsoft_domain};
