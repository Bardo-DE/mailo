//! What the client does in `mail-core` for a caller that has no store: the same calls, with the
//! store the client's.
//!
//! Each handle ([`Client::compose`], [`Client::template`], ...) is named for the `mail-core` module
//! it calls, and each of its methods for the function, taking what that function takes but the
//! store. Each file is one target module's calls, so the module's conversion edits its file alone.
//! They are `async`: the module functions they call read or write through a transaction.

mod attach;
mod compose;
mod compose_modes;
mod compose_more;
mod compose_weight;
mod contacts;
mod contacts_groups;
mod contacts_people;
mod contacts_sync;
mod erase;
mod export;
mod export_more;
mod folder;
mod follow_up;
mod graph_push;
mod history;
mod identity;
mod identity_more;
mod invite;
mod label;
mod pgp;
mod pgp_keys;
mod phishing;
mod preview;
mod print;
mod query;
mod receipt;
mod rules_block;
mod rules_manage;
mod rules_manage_more;
mod signature;
mod signature_more;
mod smime;
mod smime_certs;
mod snooze;
mod sync;
mod sync_caps;
mod template;
mod transfer;

pub use attach::Attach;
pub use compose::Compose;
pub use contacts::Contacts;
pub use contacts_groups::ContactsGroups;
pub use contacts_people::ContactsPeople;
pub use contacts_sync::{ContactSync, KeptBook, Run, SyncState, SyncedAccount};
pub use erase::EraseCalls;
pub use export::Export;
pub use folder::Folder;
pub use follow_up::FollowUp;
pub use graph_push::GraphPushCalls;
pub use history::History;
pub use identity::IdentityCalls;
pub use invite::Invite;
pub use label::Labels;
pub use pgp::Pgp;
pub use pgp_keys::PgpKeys;
pub use phishing::Phishing;
pub use preview::Preview;
pub use print::Print;
pub use query::Query;
pub use receipt::Receipt;
pub use rules_block::RulesBlockCalls;
pub use rules_manage::RulesManage;
pub use signature::SignatureCalls;
pub use smime::Smime;
pub use smime_certs::SmimeCerts;
pub use snooze::Snooze;
pub use sync::Sync;
pub use template::Templates;
pub use transfer::Transfer;
