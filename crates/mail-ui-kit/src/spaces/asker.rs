//! How an account reaches a Space: the Space asks for it, and is given it.

use crate::space::SpaceId;
use mail_domain::AccountId;
use tokio::sync::mpsc::UnboundedSender;

/// A Space that asked for an account to be added. Whoever adds it gives it here, from any window
/// or thread, and knows nothing else of Spaces: the window whose Spaces these are puts it in the
/// one that asked. Only that window makes one ([`super::SpacesHandle::asker`]), so what belongs to
/// no Space (Settings, a terminal) has none to give to, and its account joins none.
#[derive(Debug, Clone)]
pub struct Asker {
    pub(super) space: SpaceId,
    pub(super) to: UnboundedSender<(SpaceId, AccountId)>,
}

impl PartialEq for Asker {
    fn eq(&self, other: &Self) -> bool {
        self.space == other.space && self.to.same_channel(&other.to)
    }
}

impl Eq for Asker {}

impl Asker {
    /// The account it asked for.
    pub fn give(&self, account: AccountId) {
        if self.to.send((self.space, account)).is_err() {
            log::warn!("the window of the Space that asked for an account has closed");
        }
    }
}
