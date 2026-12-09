//! Where there is no session bus: nothing is served.

use mail_core::client::profile::ProfileId;

/// Never constructed.
#[derive(Debug, Clone)]
pub struct Requests;

pub fn serve(_profile: &ProfileId) -> Option<Requests> {
    None
}
