//! The launcher entry's messages on the real session bus, from a task of their own.
//!
//! The window only queues an [`Update`]; this task reaches the bus when there is first
//! something to say and keeps the one connection for the life of the process, because a dock
//! forgets a count when its sender leaves the bus. A burst of counts is coalesced to the newest.
//! No bus (a bare X session, a container) or a refused emit costs one line on the terminal, not
//! one per count, and is tried again with the next count.

use super::unity::{Bus, INTERFACE, MEMBER, PATH, Update};
use std::collections::HashMap;
use tokio::runtime::Handle;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use zbus::Connection;
use zbus::names::BusName;
use zbus::zvariant::Value;

/// The queue to the task that talks to the session bus.
pub(super) struct Session(UnboundedSender<Update>);

impl Session {
    /// Start the task on `runtime`.
    pub(super) fn start(runtime: &Handle) -> Session {
        let (queue, updates) = unbounded_channel();
        runtime.spawn(serve(updates));
        Session(queue)
    }
}

impl Bus for Session {
    fn emit(&self, update: Update) {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "only fails once the task has gone, and then there is nobody to show it to"
        )]
        let _ = self.0.send(update);
    }
}

async fn serve(mut updates: UnboundedReceiver<Update>) {
    let mut connection: Option<Connection> = None;
    let mut complained = false;
    while let Some(mut update) = updates.recv().await {
        while let Ok(newer) = updates.try_recv() {
            update = newer;
        }
        let sent = match &connection {
            Some(connection) => emit(connection, &update).await,
            None => match Connection::session().await {
                Ok(opened) => {
                    let sent = emit(&opened, &update).await;
                    connection = Some(opened);
                    sent
                }
                Err(e) => Err(e),
            },
        };
        if let Err(e) = sent {
            connection = None;
            if !complained {
                eprintln!("could not show the unread count on the launcher: {e}");
                complained = true;
            }
        }
    }
}

async fn emit(connection: &Connection, update: &Update) -> zbus::Result<()> {
    let properties: HashMap<&str, Value<'_>> = HashMap::from([
        ("count", Value::from(update.count)),
        ("count-visible", Value::from(update.count_visible)),
    ]);
    connection
        .emit_signal(
            None::<BusName<'_>>,
            PATH,
            INTERFACE,
            MEMBER,
            &(update.app_uri.as_str(), properties),
        )
        .await
}
