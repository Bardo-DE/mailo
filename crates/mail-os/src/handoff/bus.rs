//! The session-bus half of [`super`] that calls: handing an ask to a running window.

use super::{name_of, path_of};
use mail_core::client::profile::ProfileId;
use std::collections::HashMap;
use zbus::blocking::Connection;
use zbus::zvariant::Value;

/// Hand the ask written as `uri` to `profile`'s running window, with the activation `token` of the click. True when
/// a window took it; false when none is running (or there is no bus), and then the caller opens
/// a window of its own.
pub fn deliver(profile: &ProfileId, uri: &str, token: Option<&str>) -> bool {
    call(
        profile,
        "Open",
        &(vec![uri.to_owned()], platform_data(token)),
    )
}

/// The `platform_data` a call carries: the activation `token`, when there is one.
fn platform_data(token: Option<&str>) -> HashMap<&str, Value<'_>> {
    let mut data = HashMap::new();
    if let Some(token) = token {
        data.insert("activation-token", Value::from(token));
    }
    data
}

/// Call `method` of `org.freedesktop.Application` on `profile`'s running window. False when there
/// is no bus or no window owns the name.
fn call<B>(profile: &ProfileId, method: &str, body: &B) -> bool
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let Ok(connection) = Connection::session() else {
        return false;
    };
    connection
        .call_method(
            Some(name_of(profile).as_str()),
            path_of(profile).as_str(),
            Some("org.freedesktop.Application"),
            method,
            body,
        )
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every Profile's name and path are ones the bus takes.
    #[test]
    fn every_profiles_name_and_path_are_valid_on_the_bus() {
        let work = ProfileId::try_from("1a2b3c4d".to_owned()).expect("a profile id");
        for profile in [ProfileId::default(), work] {
            let name = name_of(&profile);
            assert!(
                zbus::names::WellKnownName::try_from(name.as_str()).is_ok(),
                "{name}"
            );
            let path = path_of(&profile);
            assert!(
                zbus::zvariant::ObjectPath::try_from(path.as_str()).is_ok(),
                "{path}"
            );
        }
    }

    #[test]
    fn a_call_carries_the_activation_token_only_when_there_is_one() {
        let data = platform_data(Some("xdg-1"));
        assert_eq!(data.len(), 1);
        assert_eq!(data.get("activation-token"), Some(&Value::from("xdg-1")));
        assert!(platform_data(None).is_empty());
    }
}
