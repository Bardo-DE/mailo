//! The session-bus half of [`super`]: serving `org.freedesktop.Application` from the running
//! window, and calling it.

use super::{Asked, name_of, path_of};
use mail_core::client::profile::ProfileId;
use std::collections::HashMap;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use zbus::zvariant::{OwnedValue, Value};
use zbus::{Connection, connection::Builder};

/// A window's answering: the task that holds the bus connection, and so the name, for as long as
/// this is held.
#[derive(Debug)]
pub struct Serving(JoinHandle<()>);

impl Drop for Serving {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The token a call's `platform_data` carries: `activation-token`, a string (the key is
/// `desktop-startup-id` on X11, which no compositor here consumes).
fn token_of(mut platform_data: HashMap<String, OwnedValue>) -> Option<String> {
    platform_data
        .remove("activation-token")
        // A token that is not a string is no token.
        .and_then(|value| String::try_from(value).ok())
        .filter(|token| !token.is_empty())
}

/// The object a caller's `org.freedesktop.Application` calls land on.
struct Application(Box<dyn Fn(Asked) + Send + Sync>);

impl Application {
    fn heard(&self, uris: Vec<String>, platform_data: HashMap<String, OwnedValue>) {
        (self.0)(Asked {
            uris,
            token: token_of(platform_data),
        });
    }
}

#[zbus::interface(name = "org.freedesktop.Application")]
impl Application {
    fn activate(&self, platform_data: HashMap<String, OwnedValue>) {
        self.heard(Vec::new(), platform_data);
    }

    fn open(&self, uris: Vec<String>, platform_data: HashMap<String, OwnedValue>) {
        self.heard(uris, platform_data);
    }

    fn activate_action(
        &self,
        _name: String,
        _parameter: Vec<OwnedValue>,
        platform_data: HashMap<String, OwnedValue>,
    ) {
        self.heard(Vec::new(), platform_data);
    }
}

/// Claim `profile`'s name and start answering on `runtime`, `heard` hearing each call there. The
/// claim is made by a task, so this returns before it is: when the bus is out of reach or another
/// window already owns the name, that is logged, and this window simply is not handed to.
pub fn serve(
    profile: &ProfileId,
    runtime: &Handle,
    heard: impl Fn(Asked) + Send + Sync + 'static,
) -> std::io::Result<Option<Serving>> {
    let (name, path) = (name_of(profile), path_of(profile));
    let application = Application(Box::new(heard));
    Ok(Some(Serving(runtime.spawn(async move {
        match claim(name, path, application).await {
            Ok(_owned) => std::future::pending::<()>().await,
            Err(why) => log::warn!("opening a conversation from outside is off: {why}"),
        }
    }))))
}

/// The connection that owns `name` and answers at `path` with `application`.
async fn claim(name: String, path: String, application: Application) -> zbus::Result<Connection> {
    Builder::session()?
        .name(name)?
        .allow_name_replacements(false)
        .replace_existing_names(false)
        .serve_at(path, application)?
        .build()
        .await
}

/// Hand the ask written as `uri` to `profile`'s running window, with the activation `token` of the
/// click, as `Open` of `org.freedesktop.Application`. True when a window took it; false when none
/// is running (or there is no bus), and then the caller opens a window of its own.
pub async fn deliver(profile: &ProfileId, uri: &str, token: Option<&str>) -> bool {
    let Ok(connection) = Connection::session().await else {
        return false;
    };
    let (name, path) = (name_of(profile), path_of(profile));
    let body = (vec![uri.to_owned()], platform_data(token));
    connection
        .call_method(
            Some(name.as_str()),
            path.as_str(),
            Some("org.freedesktop.Application"),
            "Open",
            &body,
        )
        .await
        .is_ok()
}

/// The `platform_data` a call carries: the activation `token`, when there is one.
fn platform_data(token: Option<&str>) -> HashMap<&str, Value<'_>> {
    let mut data = HashMap::new();
    if let Some(token) = token {
        data.insert("activation-token", Value::from(token));
    }
    data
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
    fn the_token_is_the_activation_token_string_and_nothing_empty() {
        let data = |key: &str, value: Value<'_>| {
            HashMap::from([(key.to_owned(), OwnedValue::try_from(value).unwrap())])
        };
        assert_eq!(
            token_of(data("activation-token", Value::from("xdg-1"))),
            Some("xdg-1".to_owned())
        );
        assert_eq!(token_of(data("activation-token", Value::from(""))), None);
        assert_eq!(token_of(data("activation-token", Value::from(7u32))), None);
        assert_eq!(token_of(data("other", Value::from("xdg-1"))), None);
        assert_eq!(token_of(HashMap::new()), None);
    }

    #[test]
    fn a_call_carries_the_activation_token_only_when_there_is_one() {
        let data = platform_data(Some("xdg-1"));
        assert_eq!(data.len(), 1);
        assert_eq!(data.get("activation-token"), Some(&Value::from("xdg-1")));
        assert!(platform_data(None).is_empty());
    }
}
