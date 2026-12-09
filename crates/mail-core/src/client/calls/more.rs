//! Calls in `mail-core` the window makes that the first stages did not wrap: the same functions, with the store the client's.
#![allow(
    unused_imports,
    reason = "the same imports open every call set; each uses only some of them"
)]
// Generated from a list of function names; each is the `mail-core` function of the same name.

mod signature {
    use crate::client::CallError;
    use crate::client::Client;
    use crate::signature::*;
    use mail_domain::AccountId;
    use mail_domain::*;
    use mail_logic::accounts::Configured;
    use mail_logic::editor::Doc;
    use mail_store::*;

    /// What the client calls in `crate::signature`.
    #[derive(Clone, Copy, Debug)]
    pub struct SignatureCalls<'a>(pub(in super::super) &'a Client);

    impl Client {
        /// `crate::signature`, over this client's store.
        pub fn signing(&self) -> SignatureCalls<'_> {
            SignatureCalls(self)
        }
    }

    impl SignatureCalls<'_> {
        /// `crate::signature::of_identity`.
        pub fn of_identity(&self, identity: IdentityId) -> Result<Vec<Signature>, CallError> {
            crate::signature::of_identity(self.0.store(), identity)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::signature::default_for`.
        pub fn default_for(
            &self,
            identity: IdentityId,
            purpose: SignatureUse,
        ) -> Result<Option<Signature>, CallError> {
            crate::signature::default_for(self.0.store(), identity, purpose)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::signature::restore`.
        pub fn restore(&self, had: &Signature) -> Result<(), CallError> {
            crate::signature::restore(self.0.store(), had).map_err(crate::client::CallError::from)
        }
    }
}
pub use signature::SignatureCalls;

mod identity {
    use crate::client::CallError;
    use crate::client::Client;
    use crate::identity::*;
    use mail_domain::AccountId;
    use mail_domain::account::Typed;
    use mail_domain::*;
    use mail_logic::accounts::Configured;
    use mail_logic::editor::Doc;
    use mail_store::*;

    /// What the client calls in `crate::identity`.
    #[derive(Clone, Copy, Debug)]
    pub struct IdentityCalls<'a>(pub(in super::super) &'a Client);

    impl Client {
        /// `crate::identity`, over this client's store.
        pub fn identities(&self) -> IdentityCalls<'_> {
            IdentityCalls(self)
        }
    }

    impl IdentityCalls<'_> {
        /// `crate::identity::of_account`.
        pub fn of_account(&self, account: AccountId) -> Result<Vec<Identity>, CallError> {
            crate::identity::of_account(self.0.store(), account)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::identity::set_name`.
        pub fn set_name(&self, account: AccountId, typed: &str) -> Result<Identity, CallError> {
            crate::identity::set_name(self.0.store(), account, typed)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::identity::add_alias`.
        pub fn add_alias(&self, account: AccountId, typed: &Typed) -> Result<Identity, CallError> {
            crate::identity::add_alias(self.0.store(), account, typed)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::identity::edit`.
        pub fn edit(&self, id: IdentityId, typed: &Typed) -> Result<Identity, CallError> {
            crate::identity::edit(self.0.store(), id, typed).map_err(crate::client::CallError::from)
        }
    }
}
pub use identity::IdentityCalls;

mod rules_block {
    use crate::client::CallError;
    use crate::client::Client;
    use crate::rules::block::*;
    use mail_domain::AccountId;
    use mail_domain::*;
    use mail_logic::accounts::Configured;
    use mail_logic::editor::Doc;
    use mail_logic::rules::block::Blocked;
    use mail_store::*;

    /// What the client calls in `crate::rules::block`.
    #[derive(Clone, Copy, Debug)]
    pub struct RulesBlockCalls<'a>(pub(in super::super) &'a Client);

    impl Client {
        /// `crate::rules::block`, over this client's store.
        pub fn blocking(&self) -> RulesBlockCalls<'_> {
            RulesBlockCalls(self)
        }
    }

    impl RulesBlockCalls<'_> {
        /// `crate::rules::block::who_to_block`.
        pub fn who_to_block(
            &self,
            thread: ThreadId,
        ) -> Result<Option<mail_domain::EmailAddress>, CallError> {
            crate::rules::block::who_to_block(self.0.store(), thread)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::rules::block::block`.
        pub fn block(&self, account: AccountId, email: &str) -> Result<Blocked, CallError> {
            crate::rules::block::block(self.0.store(), account, email)
                .map_err(crate::client::CallError::from)
        }
    }
}
pub use rules_block::RulesBlockCalls;

mod erase {
    use crate::client::CallError;
    use crate::client::Client;
    use crate::erase::*;
    use jiff::Timestamp;
    use mail_domain::AccountId;
    use mail_domain::*;
    use mail_logic::accounts::Configured;
    use mail_logic::editor::Doc;
    use mail_logic::erase::Policy;
    use mail_store::*;

    /// What the client calls in `crate::erase`.
    #[derive(Clone, Copy, Debug)]
    pub struct EraseCalls<'a>(pub(in super::super) &'a Client);

    impl Client {
        /// `crate::erase`, over this client's store.
        pub fn erasing(&self) -> EraseCalls<'_> {
            EraseCalls(self)
        }
    }

    impl EraseCalls<'_> {
        /// `crate::erase::sweep`.
        pub fn sweep(&self, policy: &Policy, now: Timestamp) -> Vec<MessageId> {
            if policy.idle() {
                return Vec::new();
            }
            let accounts = crate::Logged::or_log_default(
                self.0.net().roster(),
                "the accounts could not be read",
            );
            crate::erase::sweep(self.0.store(), &accounts, policy, now)
        }
    }
}
pub use erase::EraseCalls;

mod export {

    use crate::client::CallError;
    use crate::export::*;
    use mail_domain::AccountId;
    use mail_domain::*;
    use mail_logic::accounts::Configured;
    use mail_logic::editor::Doc;
    use mail_store::*;

    impl super::super::export::Export<'_> {
        /// `crate::export::raw_message`.
        pub fn raw_message(&self, id: MessageId) -> Result<Option<Vec<u8>>, CallError> {
            crate::export::raw_message(self.0.store(), id).map_err(crate::client::CallError::from)
        }
    }
}
mod signature_more {

    use crate::client::CallError;
    use crate::signature::*;
    use mail_domain::AccountId;
    use mail_domain::*;
    use mail_logic::accounts::Configured;
    use mail_logic::editor::Doc;
    use mail_store::*;

    impl super::signature::SignatureCalls<'_> {
        /// `crate::signature::every`.
        pub fn every(&self) -> Result<Vec<(Identity, Vec<Signature>)>, CallError> {
            crate::signature::every(self.0.store()).map_err(crate::client::CallError::from)
        }

        /// `crate::signature::create`.
        pub fn create(&self, identity: IdentityId, name: &str) -> Result<Signature, CallError> {
            crate::signature::create(self.0.store(), identity, name)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::signature::write`.
        pub fn write(&self, id: SignatureId, doc: &Doc) -> Result<Signature, CallError> {
            crate::signature::write(self.0.store(), id, doc).map_err(crate::client::CallError::from)
        }

        /// `crate::signature::rename`.
        pub fn rename(&self, id: SignatureId, name: &str) -> Result<Signature, CallError> {
            crate::signature::rename(self.0.store(), id, name)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::signature::make_default`.
        pub fn make_default(
            &self,
            id: SignatureId,
            purpose: SignatureUse,
            default: IsDefault,
        ) -> Result<Signature, CallError> {
            crate::signature::make_default(self.0.store(), id, purpose, default)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::signature::delete`.
        pub fn delete(&self, id: SignatureId) -> Result<Signature, CallError> {
            crate::signature::delete(self.0.store(), id).map_err(crate::client::CallError::from)
        }
    }
}
mod identity_more {

    use crate::client::CallError;
    use crate::identity::*;
    use mail_domain::AccountId;
    use mail_domain::*;
    use mail_logic::accounts::Configured;
    use mail_logic::editor::Doc;
    use mail_store::*;

    impl super::identity::IdentityCalls<'_> {
        /// `crate::identity::remove_alias`.
        pub fn remove_alias(&self, id: IdentityId) -> Result<(), CallError> {
            crate::identity::remove_alias(self.0.store(), id)
                .map_err(crate::client::CallError::from)
        }
    }
}
mod graph_push {
    use crate::client::CallError;
    use crate::client::Client;
    use crate::sync::graph_push::*;
    use mail_domain::AccountId;
    use mail_domain::*;
    use mail_logic::accounts::Configured;
    use mail_logic::editor::Doc;
    use mail_store::*;

    /// What the client calls in `crate::sync::graph_push`.
    #[derive(Clone, Copy, Debug)]
    pub struct GraphPushCalls<'a>(pub(in super::super) &'a Client);

    impl Client {
        /// `crate::sync::graph_push`, over this client's store.
        pub fn graph_pushing(&self) -> GraphPushCalls<'_> {
            GraphPushCalls(self)
        }
    }

    impl GraphPushCalls<'_> {
        /// `crate::sync::graph_push::relay`.
        pub fn relay(&self, account: AccountId) -> Option<String> {
            crate::sync::graph_push::relay(self.0.store(), account)
        }

        /// `crate::sync::graph_push::set_relay`.
        pub fn set_relay(
            &self,
            account: AccountId,
            text: &str,
        ) -> Result<Option<String>, CallError> {
            crate::sync::graph_push::set_relay(self.0.store(), account, text)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::sync::graph_push::relayed`.
        pub fn relayed(&self, account: &Configured) -> bool {
            crate::sync::graph_push::relayed(self.0.store(), account)
        }
    }
}
pub use graph_push::GraphPushCalls;

mod rules_manage {

    use crate::client::CallError;
    use crate::rules::manage::*;
    use jiff::Timestamp;
    use mail_domain::AccountId;
    use mail_domain::*;
    use mail_logic::accounts::Configured;
    use mail_logic::editor::Doc;
    use mail_logic::rules::manage::Sending;
    use mail_store::*;

    impl super::super::rules_manage::RulesManage<'_> {
        /// `crate::rules::manage::templates`.
        pub fn templates(&self, account: AccountId) -> Vec<String> {
            crate::rules::manage::templates(self.0.store(), account)
        }

        /// `crate::rules::manage::apply_to`.
        pub fn apply_to(
            &self,
            threads: &[mail_domain::ThreadId],
            sending: Sending,
            now: Timestamp,
        ) -> Result<usize, CallError> {
            crate::rules::manage::apply_to(self.0.store(), threads, sending, now)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::rules::manage::would_send`.
        pub fn would_send(&self, threads: &[mail_domain::ThreadId]) -> bool {
            crate::rules::manage::would_send(self.0.store(), threads)
        }
    }
}
mod compose {

    use crate::client::CallError;
    use crate::compose::*;
    use mail_domain::AccountId;
    use mail_domain::*;
    use mail_logic::accounts::Configured;
    use mail_logic::editor::Doc;
    use mail_store::*;

    impl super::super::compose::Compose<'_> {
        /// `crate::compose::sending_identities`.
        pub fn sending_identities(&self) -> Vec<Identity> {
            crate::compose::sending_identities(self.0.store())
        }
    }
}
mod compose_weight {

    use crate::client::CallError;
    use crate::compose::*;
    use mail_domain::AccountId;
    use mail_domain::*;
    use mail_logic::accounts::Configured;
    use mail_logic::compose::weight::{SendLimit, Weight};
    use mail_logic::editor::Doc;
    use mail_store::*;

    impl super::super::compose::Compose<'_> {
        /// `crate::compose::send_limit`.
        pub fn send_limit(&self, account: &AccountId) -> SendLimit {
            crate::compose::send_limit(self.0.store(), account)
        }

        /// `crate::compose::can_ask_delivery_report`.
        pub fn can_ask_delivery_report(&self, account: &AccountId) -> bool {
            crate::compose::can_ask_delivery_report(self.0.store(), account)
        }

        /// `crate::compose::weigh`.
        pub fn weigh(&self, draft: &Draft) -> Weight {
            crate::compose::weigh(self.0.store(), draft)
        }
    }
}
mod compose_modes {

    use crate::client::CallError;
    use crate::compose::*;
    use jiff::Timestamp;
    use mail_domain::AccountId;
    use mail_domain::*;
    use mail_logic::accounts::Configured;
    use mail_logic::compose::Redirected;
    use mail_logic::editor::Doc;
    use mail_store::*;

    impl super::super::compose::Compose<'_> {
        /// `crate::compose::redirect`.
        pub fn redirect(
            &self,
            message: MessageId,
            to: &[Address],
            grace: jiff::SignedDuration,
            now: Timestamp,
        ) -> Result<Redirected, CallError> {
            crate::compose::redirect(self.0.store(), message, to, grace, now)
                .map_err(crate::client::CallError::from)
        }
    }
}
mod sync_caps {

    use crate::client::CallError;
    use crate::sync::*;
    use mail_domain::AccountId;
    use mail_domain::*;
    use mail_logic::accounts::Configured;
    use mail_logic::editor::Doc;
    use mail_store::*;

    impl super::super::sync::Sync<'_> {
        /// `crate::sync::caps_of`.
        pub fn caps_of(&self, account: AccountId) -> Option<AccountCaps> {
            crate::sync::caps_of(self.0.store(), account)
        }
    }
}
