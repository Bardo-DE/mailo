//! JMAP's event source (RFC 8620 §7.3): held open until it names a state this client has not
//! synced.
//!
//! The stream is opened with `closeafter=no` and a ping. A server may send its current states
//! the moment the stream opens; comparing against the cursor, rather than answering any event,
//! is what lets that first event be news only when mail did arrive between the pass and the wait.

use super::Jmap;
use crate::backend::{Answer, Error, Heard, Push};
use crate::net::NetError;
use crate::net::clients::Redirects;
use mail_domain::SyncCursor;
use mail_proto::jmap::{EventKind, EventStream, StateChange};
use std::time::Duration;

/// How often the server is asked to ping. Also how silence is judged: three missed pings and
/// the connection is taken for dead, however the network hid it.
const PING: Duration = Duration::from_secs(60);
/// Longest one stream is held before it is reopened, so a connection a proxy silently broke is
/// replaced within this even when pings are somehow getting through.
const HOLD: Duration = Duration::from_secs(25 * 60);

impl Jmap {
    async fn heard(&self, since: Option<&SyncCursor>) -> Result<Heard, Error> {
        let client = self.session().await?;
        let synced = match since {
            Some(SyncCursor::Jmap {
                email_state,
                mailbox_state,
            }) => Some((email_state.clone(), mailbox_state.clone())),
            _ => None,
        };
        // Its own client: the shared one times a request out after thirty seconds, and a stream
        // is one request that lasts as long as it is useful.
        let http = crate::net::clients::build(
            crate::net::clients::account_builder(Redirects::Standard)
                .connect_timeout(Duration::from_secs(30)),
        )?;
        let Some(mut response) = client.events(&http, PING).await? else {
            return Ok(Heard::Nothing);
        };
        let account = client.session.account.as_str();
        let mut stream = EventStream::new();
        let deadline = self.clock.now() + HOLD;
        loop {
            let chunk = tokio::select! {
                chunk = response.chunk() => chunk,
                () = self.clock.sleep(PING * 3) => return Ok(Heard::Nothing),
                () = self.clock.sleep_until(deadline) => return Ok(Heard::Nothing),
            };
            let Some(bytes) = chunk.map_err(|e| NetError::connect("JMAP push", e))? else {
                return Ok(Heard::Nothing);
            };
            // A stream that will not end its events is one that ended: the interval is the floor.
            let events = match stream.feed(&bytes) {
                Ok(events) => events,
                Err(e) => {
                    log::warn!("JMAP push: {e}");
                    return Ok(Heard::Nothing);
                }
            };
            for event in events {
                if event.kind != EventKind::State {
                    continue;
                }
                // A push that does not parse is a push; the pass that follows will say whether
                // anything changed.
                let Ok(change) = event.data.parse::<StateChange>() else {
                    return Ok(Heard::News);
                };
                if news(&change, account, synced.as_ref()) {
                    return Ok(Heard::News);
                }
            }
        }
    }
}

impl Push for Jmap {
    fn hear<'a>(&'a self, since: Option<&'a SyncCursor>) -> Answer<'a, Result<Heard, Error>> {
        Box::pin(async move { self.noted(self.heard(since).await).await })
    }
}

/// Whether `change` names an email or mailbox state other than the one synced to.
fn news(change: &StateChange, account: &str, synced: Option<&(String, String)>) -> bool {
    let Some((email, mailbox)) = synced else {
        return true;
    };
    change.state(account, "Email").is_some_and(|s| s != email)
        || change
            .state(account, "Mailbox")
            .is_some_and(|s| s != mailbox)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(email: &str) -> StateChange {
        StateChange {
            changed: vec![(
                "A1".to_owned(),
                vec![("Email".to_owned(), email.to_owned())],
            )],
        }
    }

    #[test]
    fn only_a_state_not_yet_synced_is_news() {
        let synced = ("e1".to_owned(), "m1".to_owned());
        assert!(!news(&change("e1"), "A1", Some(&synced)));
        assert!(news(&change("e2"), "A1", Some(&synced)));
        // Another account's change is not this one's.
        assert!(!news(&change("e2"), "B2", Some(&synced)));
        // Nothing synced yet: anything is worth a pass.
        assert!(news(&change("e1"), "A1", None));
    }
}
