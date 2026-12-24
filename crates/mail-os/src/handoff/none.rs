//! Where there is no session bus: nothing is delivered and nothing served.

use super::Asked;
use mail_core::client::profile::ProfileId;

/// Never made.
#[derive(Debug)]
pub struct Serving;

pub fn deliver(_profile: &ProfileId, _uri: &str, _token: Option<&str>) -> bool {
    false
}

pub fn serve(
    _profile: &ProfileId,
    _heard: impl Fn(Asked) + Send + Sync + 'static,
) -> std::io::Result<Option<Serving>> {
    Ok(None)
}
