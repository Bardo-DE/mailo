//! What a mail server is asked, as small traits a protocol implements, with no store in them.
//!
//! [`Pull`] reads: the folders, a page of what changed, the messages named. [`Remote`] does: one
//! [`Action`] at a time. The rest ([`Search`], [`Push`], [`Quota`], [`AutoReply`]) are what only
//! some servers offer, as are [`Recheck`], [`Parts`] and [`Drafts`]. [`Books`] is an address book
//! server's.
//! Nothing here keeps anything: the caller (`mail_core::runtime`) decides what is wanted, saves
//! what comes, and saves the cursor last. `mail-store` is not among this crate's dependencies,
//! so it cannot.
//!
//! Every method takes `&self`, so one session serves them all and a wait can sit beside a pass.

pub mod carddav;
mod error;
pub mod graph;
mod interface;
pub mod jmap;
mod login;
pub mod socket;

pub use error::{Error, proto_retry};
pub use interface::{
    Action, Answer, AutoReply, BookChanges, Books, Bytes, CardCopy, CardDelete, CardPut, Depth,
    Described, Did, DraftFolder, Drafts, FoundBook, Gone, Got, Heard, Hits, How, Letter, Listing,
    Message, Named, Next, Page, Parts, Pull, Push, Put, Quota, Recheck, Remote, Removed, Search,
    Seen, Start, Submit,
};
pub use login::Login;
