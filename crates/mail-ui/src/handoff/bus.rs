//! The session-bus half of [`super`]: serving `org.freedesktop.Application` from the window, and
//! (calling it is `mail_os::handoff::deliver`).

use mail_core::client::profile::ProfileId;
use mail_os::handoff::{name_of, path_of};
use mail_ui_model::ask::{ActivationToken, Open, Raise, opens_of};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use zbus::blocking::{Connection, connection::Builder};
use zbus::zvariant::OwnedValue;

/// What the window reads asks from, as a root context. The bus connection is held with it, so
/// the name is owned for as long as the window's contexts are.
#[derive(Clone)]
pub struct Requests {
    queue: Arc<Mutex<Option<Reading>>>,
    _connection: Option<Connection>,
}

/// The queue as the window that reads it holds it.
pub type Reading = UnboundedReceiver<Open>;

impl std::fmt::Debug for Requests {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Requests(..)")
    }
}

impl Requests {
    /// A queue with nobody serving it, for a test to push into.
    pub fn local() -> (Requests, UnboundedSender<Open>) {
        let (sender, queue) = unbounded_channel();
        let requests = Requests {
            queue: Arc::new(Mutex::new(Some(queue))),
            _connection: None,
        };
        (requests, sender)
    }

    /// The queue, once: the window reads it on the thread that draws.
    pub fn take(&self) -> Option<Reading> {
        self.queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

/// The token a call's `platform_data` carries: `activation-token`, a string (the key is
/// `desktop-startup-id` on X11, which no compositor here consumes).
fn token_of(mut platform_data: HashMap<String, OwnedValue>) -> Option<ActivationToken> {
    platform_data
        .remove("activation-token")
        .and_then(|value| String::try_from(value).ok())
        .and_then(ActivationToken::new)
}

/// The object a caller's `org.freedesktop.Application` calls land on.
struct Application(UnboundedSender<Open>);

#[zbus::interface(name = "org.freedesktop.Application")]
impl Application {
    fn activate(&self, platform_data: HashMap<String, OwnedValue>) {
        let token = token_of(platform_data);
        #[expect(
            clippy::let_underscore_must_use,
            reason = "the fake server's client may have hung up first"
        )]
        let _ = self.0.send(Open::new(Raise, token));
    }

    fn open(&self, uris: Vec<String>, platform_data: HashMap<String, OwnedValue>) {
        for open in opens_of(&uris, token_of(platform_data)) {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the fake server's client may have hung up first"
            )]
            let _ = self.0.send(open);
        }
    }

    fn activate_action(
        &self,
        _name: String,
        _parameter: Vec<OwnedValue>,
        platform_data: HashMap<String, OwnedValue>,
    ) {
        let token = token_of(platform_data);
        #[expect(
            clippy::let_underscore_must_use,
            reason = "the fake server's client may have hung up first"
        )]
        let _ = self.0.send(Open::new(Raise, token));
    }
}

/// Claim `profile`'s name and start answering, or `None` when the bus is out of reach or another
/// window already owns the name (this one then simply is not handed to).
pub fn serve(profile: &ProfileId) -> Option<Requests> {
    let (requests, sender) = Requests::local();
    let (name, path) = (name_of(profile), path_of(profile));
    let connection = Builder::session()
        .and_then(|builder| builder.name(name))
        .and_then(|builder| {
            builder
                .allow_name_replacements(false)
                .replace_existing_names(false)
                .serve_at(path, Application(sender))
        })
        .and_then(Builder::build)
        .map_err(|e| eprintln!("opening a conversation from outside is off: {e}"))
        .ok()?;
    Some(Requests {
        _connection: Some(connection),
        ..requests
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::Value;

    #[test]
    fn the_token_is_the_activation_token_string_and_nothing_empty() {
        let data = |key: &str, value: Value<'_>| {
            HashMap::from([(key.to_owned(), OwnedValue::try_from(value).unwrap())])
        };
        assert_eq!(
            token_of(data("activation-token", Value::from("xdg-1"))),
            ActivationToken::new("xdg-1")
        );
        assert_eq!(token_of(data("activation-token", Value::from(""))), None);
        assert_eq!(token_of(data("activation-token", Value::from(7u32))), None);
        assert_eq!(token_of(data("other", Value::from("xdg-1"))), None);
        assert_eq!(token_of(HashMap::new()), None);
    }
}
