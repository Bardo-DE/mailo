//! IMAP (RFC 9051): the connection an account's operations go on, one after another.
//!
//! A pass is many operations, and a connection each would be a TLS handshake and a sign-in each.
//! So the one an operation finished on is kept for the next, which begins with its first command
//! and not with a greeting.

mod ask;
mod change;
mod read;

pub(crate) use ask::Within;

use super::Line;
use super::drive::{QUIET, drive_within};
use crate::backend::{Answer, Error};
use crate::net::time::Clock;
use crate::net::{NetError, Transport};
use crate::secrets::TokenSource;
use crate::secrets::tokens::{AfterRefusal, Token};
use mail_domain::{AccountCaps, AccountId, Endpoint, ProtoOp, RemoteRef, Retry, Retryable};
use mail_logic::fetch::IDLE_REARM;
use mail_proto::{Backend, IoReady, Machine, Progress, ProtoError, ProtoOutcome};
use std::pin::Pin;
use std::sync::Arc;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

/// Opens a connection to the server in place of [`Transport::connect`]: what a test hands over to
/// play the server in memory, on a paused clock.
pub type Dial = Arc<
    dyn Fn() -> Pin<Box<dyn Future<Output = Result<Transport, NetError>> + Send>> + Send + Sync,
>;

/// One account's connection to its server.
pub(crate) struct Imap<B> {
    account: AccountId,
    /// `None` for an account that keeps its mail here.
    server: Option<Endpoint>,
    dial: Option<Dial>,
    /// Keeps the account's tokens fresh between and within operations. `None` signs in with what
    /// the session was built with.
    tokens: Option<Arc<dyn TokenSource>>,
    clock: Clock,
    /// Held for the whole of an operation: a session is one dialogue.
    wire: Mutex<Wire<B>>,
}

struct Wire<B> {
    backend: B,
    /// The connection the last operation finished on, or the one [`Imap::reach`] opened.
    kept: Option<Line>,
}

impl<B: Backend> Imap<B> {
    pub fn new(account: AccountId, server: Option<Endpoint>, backend: B) -> Self {
        Self {
            account,
            server,
            dial: None,
            tokens: None,
            clock: Clock::system(),
            wire: Mutex::new(Wire {
                backend,
                kept: None,
            }),
        }
    }

    /// Renew the account's tokens as they near expiry, and once after a refusal. The session must
    /// read its credential from the source's own cell, or a renewed one never reaches a connection.
    pub fn set_tokens(&mut self, tokens: Arc<dyn TokenSource>) {
        self.tokens = Some(tokens);
    }

    pub fn set_dial(&mut self, dial: Dial) {
        self.dial = Some(dial);
    }

    pub fn set_clock(&mut self, clock: Clock) {
        self.clock = clock;
    }

    async fn connect(&self) -> Result<Transport, Error> {
        if let Some(dial) = &self.dial {
            return Ok(dial().await?);
        }
        let Endpoint { host, port, tls } = self.server.as_ref().ok_or_else(|| {
            NetError::Unsupported("this account has no server to connect to".to_owned())
        })?;
        Ok(Transport::connect(host, *port, *tls).await?)
    }

    /// Whether the server is there: connect to it afresh, even with a connection kept from before,
    /// and keep that for the next operation.
    pub async fn reach(&self) -> Result<(), Error> {
        let mut wire = self.wire.lock().await;
        wire.kept = None;
        wire.kept = Some(Line {
            transport: self.connect().await?,
            since: self.clock.now(),
            greeted: false,
        });
        Ok(())
    }

    /// Every address the last listing found, with its size where one is known.
    pub async fn surveyed(&self) -> Vec<(RemoteRef, u64)> {
        self.wire.lock().await.backend.surveyed()
    }

    /// What the server was last seen to support.
    pub async fn believed(&self) -> AccountCaps {
        self.wire.lock().await.backend.caps().clone()
    }

    /// Do `op`, with the bytes it uploads if it uploads any: with a token that is fresh, and once
    /// more with a new one if the server refuses one that looked valid.
    ///
    /// A token can be refused before its expiry: a revoked session, a wrong clock, an issuer that
    /// shortened a lifetime. One renewal answers that, and a second would not.
    pub async fn run(
        &self,
        op: ProtoOp,
        upload: Option<Vec<u8>>,
        cancel: &CancellationToken,
    ) -> Result<ProtoOutcome, Error> {
        let mut wire = self.wire.lock().await;
        let Some(tokens) = &self.tokens else {
            return self.once(&mut wire, op, upload, cancel).await;
        };
        let before = tokens.current(Token::Incoming).await?;
        tokens.ahead(Token::Incoming).await?;
        // A connection kept from before a renewal is signed in with the token it replaced.
        if tokens.current(Token::Incoming).await? != before {
            wire.kept = None;
        }
        let first = self
            .once(&mut wire, op.clone(), upload.clone(), cancel)
            .await;
        match self.renewed(&first).await? {
            Renewed::No => first,
            Renewed::StillRefused => first.map_err(refused_fresh),
            Renewed::Yes => self
                .once(&mut wire, op, upload, cancel)
                .await
                .map_err(refused_fresh),
        }
    }

    /// Hold the dialogue `walk` on a connection of its own, signed in as every operation is.
    pub async fn walk<T>(
        &self,
        walk: impl for<'a> Fn(&'a mut B, &'a mut Transport) -> Answer<'a, Result<T, Error>>,
    ) -> Result<T, Error> {
        let mut wire = self.wire.lock().await;
        if let Some(tokens) = &self.tokens {
            tokens.ahead(Token::Incoming).await?;
        }
        let first = walk(&mut wire.backend, &mut self.connect().await?).await;
        match self.renewed(&first).await? {
            Renewed::No => first,
            Renewed::StillRefused => first.map_err(refused_fresh),
            Renewed::Yes => walk(&mut wire.backend, &mut self.connect().await?)
                .await
                .map_err(refused_fresh),
        }
    }

    /// What asking for a new token came to, where `answer` is a refused sign-in.
    async fn renewed<T>(&self, answer: &Result<T, Error>) -> Result<Renewed, Error> {
        let refused = matches!(answer, Err(e) if signed_out(e));
        let Some(tokens) = self.tokens.as_ref().filter(|_| refused) else {
            return Ok(Renewed::No);
        };
        Ok(match tokens.after_refusal(Token::Incoming).await? {
            AfterRefusal::TryAgain => Renewed::Yes,
            AfterRefusal::StillRefused => Renewed::StillRefused,
            AfterRefusal::NotRenewable => Renewed::No,
        })
    }

    /// Run one operation to completion, on the connection the last one finished on where it can.
    ///
    /// A kept connection that fails fails its operation, as a new one would have, and the next
    /// operation opens another.
    async fn once(
        &self,
        wire: &mut Wire<B>,
        op: ProtoOp,
        upload: Option<Vec<u8>>,
        cancel: &CancellationToken,
    ) -> Result<ProtoOutcome, Error> {
        if let Some(raw) = upload {
            wire.backend.stage_append(raw);
        }
        // A watch is quiet by design, parked in IDLE until there is news, and whoever waits ends
        // it at `IDLE_REARM`; this is only the floor under that.
        let quiet = match op {
            ProtoOp::Watch { .. } => IDLE_REARM + QUIET,
            _ => QUIET,
        };
        // Asked last, so nothing that can fail comes between the session agreeing to go on and the
        // operation beginning.
        let now = self.clock.now();
        let kept = wire
            .kept
            .take()
            .filter(|kept| kept.fresh(now) && (!kept.greeted || wire.backend.resume(&op)));
        let mut transport = match kept {
            Some(kept) => kept.transport,
            None => self.connect().await?,
        };
        let mut step = Step {
            backend: &mut wire.backend,
            op: Some(op),
        };
        let outcome = drive_within(&mut step, &mut transport, cancel, quiet).await?;
        // Interrupted, a session may have stopped with a command still unanswered, and the answer
        // would arrive in the middle of the next.
        if !cancel.is_cancelled() {
            wire.kept = Some(Line {
                transport,
                since: self.clock.now(),
                greeted: true,
            });
        }
        Ok(outcome)
    }

    /// Say goodbye on the kept connection and close it.
    pub async fn let_go(&self) {
        let mut wire = self.wire.lock().await;
        let farewell = wire.backend.farewell();
        if let (Some(kept), Some(farewell)) = (wire.kept.take(), farewell)
            && kept.greeted
        {
            kept.close(farewell).await;
        }
    }
}

/// `remotes` by the mailbox each is in, in the order each mailbox first appears.
///
/// A UID means something only in the mailbox it came from, and a command acts on the one mailbox
/// selected. A message is often at two addresses (Gmail's INBOX and Sent Mail; a copy in a
/// folder), and a conversation spans folders, so what is asked about messages is asked of a
/// mailbox at a time.
fn by_mailbox(remotes: Vec<RemoteRef>) -> Vec<Vec<RemoteRef>> {
    let mut groups: Vec<(Option<String>, Vec<RemoteRef>)> = Vec::new();
    for remote in remotes {
        let mailbox = match &remote {
            RemoteRef::Imap { mailbox, .. } => Some(mailbox.clone()),
            _ => None,
        };
        match groups.iter_mut().find(|(at, _)| *at == mailbox) {
            Some((_, group)) => group.push(remote),
            None => groups.push((mailbox, vec![remote])),
        }
    }
    groups.into_iter().map(|(_, group)| group).collect()
}

/// What became of a refused token.
enum Renewed {
    Yes,
    /// It was not the token that was refused, or there is no other to be had.
    No,
    /// The one refused had just been renewed.
    StillRefused,
}

/// Whether the server would not let the account in.
fn signed_out(e: &Error) -> bool {
    matches!(e.retry(), Retry::NeedsReauth)
}

/// A refusal of a sign-in the issuer has just renewed.
fn refused_fresh(e: Error) -> Error {
    match e {
        Error::Proto(ProtoError::AuthRejected(said)) => Error::RefusedFresh(said),
        e => e,
    }
}

/// One operation of a [`Backend`], as a dialogue to drive.
struct Step<'a, B> {
    backend: &'a mut B,
    op: Option<ProtoOp>,
}

impl<B: Backend> Machine for Step<'_, B> {
    type Out = ProtoOutcome;

    fn start(&mut self) -> Progress<ProtoOutcome> {
        match self.op.take() {
            Some(op) => self.backend.begin(op),
            None => Progress::Failed(ProtoError::Malformed(
                "an operation was started twice".to_owned(),
            )),
        }
    }

    fn feed(&mut self, ready: IoReady) -> Progress<ProtoOutcome> {
        self.backend.feed(ready)
    }
}
