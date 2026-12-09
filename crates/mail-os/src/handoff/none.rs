//! Where there is no session bus: nothing is delivered.

use mail_core::client::profile::ProfileId;

pub fn deliver(_profile: &ProfileId, _uri: &str, _token: Option<&str>) -> bool {
    false
}
