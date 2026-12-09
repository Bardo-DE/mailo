//! Talking to a watch through its door.
//!
//! Finding it is [`super::local`]'s; this is what is said once the door opens.

use super::wire::{self, Request, Response};
use mail_core::CoreError;
use std::io::{BufRead, BufReader, Write};

/// A connection to a watch's door.
#[derive(Debug)]
pub struct Connection {
    stream: super::local::Stream,
}

impl Connection {
    /// Ask one question and read the answer.
    pub fn ask(&mut self, request: Request) -> Result<Response, CoreError> {
        let text = wire::line(request)?;
        self.stream
            .write_all(text.as_bytes())
            .map_err(|e| CoreError::cannot("reach the watch", e))?;
        self.stream
            .flush()
            .map_err(|e| CoreError::cannot("reach the watch", e))?;

        read(&mut BufReader::new(&mut self.stream))
    }
}

/// Read one answer, and say what a failure to was in a person's words.
fn read(reader: &mut impl BufRead) -> Result<Response, CoreError> {
    let mut reply = String::new();
    reader
        .read_line(&mut reply)
        .map_err(|e| CoreError::context("the watch stopped mid-answer", e))?;
    if reply.is_empty() {
        return Err(CoreError::Wire(
            "the watch closed its door without an answer".to_owned(),
        ));
    }
    match wire::parse::<Response>(&reply) {
        Ok(response) => Ok(response),
        // Reported rather than swallowed: a version mismatch is the one failure here with a
        // specific remedy, and it is the expected state after an upgrade.
        Err(mismatch) => Err(mismatch.into()),
    }
}

/// Connect to whatever is listening at `agent`, the watch's door or a test's.
///
/// `Ok(None)` means nothing is listening.
pub fn connect_at(agent: &super::local::Agent) -> Result<Option<Connection>, CoreError> {
    Ok(agent.connect()?.map(|stream| Connection { stream }))
}
