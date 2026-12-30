//! Submission over SMTP (RFC 6409).

use super::Line;
use super::drive::drive;
use crate::{Answer, Error, Letter, Submit};
use mail_auth::TokenSource;
use mail_auth::tokens::{AfterRefusal, Token};
use mail_domain::{AccountPlan, DeliveryReport, Endpoint, RemoteRef};
use mail_net::time::Clock;
use mail_net::{NetError, Transport};
use mail_proto::smtp::{Notify, Receipt, Return};
use mail_proto::{Open, ProtoError, SignIn, SizeLimit, SmtpSession, Submission};
use std::sync::Arc;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

/// The server an account submits to.
pub struct Smtp {
    server: Endpoint,
    ehlo: String,
    username: String,
    sasl: Vec<mail_domain::SaslMech>,
    tokens: Arc<dyn TokenSource>,
    clock: Clock,
    heard: Mutex<Heard>,
}

/// What the last submission left.
struct Heard {
    /// The connection it was accepted on, signed in and open for the next.
    line: Option<(Line, Open)>,
    /// What the server's last `EHLO` said of `SIZE`, whether or not it took the message.
    size: SizeLimit,
}

impl std::fmt::Debug for Smtp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Smtp")
            .field("server", &self.server)
            .field("username", &self.username)
            .finish_non_exhaustive()
    }
}

impl Smtp {
    /// The server `plan` submits to, signing in with what `tokens` gives.
    pub fn new(
        plan: &AccountPlan,
        tokens: Arc<dyn TokenSource>,
        clock: Clock,
    ) -> Result<Self, Error> {
        let server = plan.outgoing.server().ok_or_else(|| {
            NetError::Unsupported("this account does not submit over SMTP".to_owned())
        })?;
        Ok(Self {
            server: server.clone(),
            ehlo: plan.ehlo_or("mailo.invalid"),
            username: plan.username(),
            sasl: plan.sasl(),
            tokens,
            clock,
            heard: Mutex::new(Heard {
                line: None,
                size: SizeLimit::Absent,
            }),
        })
    }

    /// Sign in as `address` and say goodbye, sending nothing. A refused sign-in is
    /// [`ProtoError::AuthRejected`].
    pub async fn check_sign_in(
        &self,
        address: &str,
        cancel: &CancellationToken,
    ) -> Result<(), Error> {
        let nothing = Letter {
            raw: Vec::new(),
            mail_from: address.to_owned(),
            rcpt_to: vec![address.to_owned()],
            delivery: DeliveryReport::Unrequested,
        };
        let submission = self.submission(&nothing).await?;
        let Endpoint { host, port, tls } = &self.server;
        let mut transport = Transport::connect(host, *port, *tls).await?;
        let mut session = SmtpSession::sign_in_only(submission);
        drive(&mut session, &mut transport, cancel).await?;
        Ok(())
    }

    /// `letter` as this server is given it, signed in with the credential held now.
    async fn submission(&self, letter: &Letter) -> Result<Submission, Error> {
        let credential = self.tokens.current(Token::Sending).await?;
        Ok(Submission {
            ehlo: self.ehlo.clone(),
            host: self.server.host.clone(),
            port: self.server.port,
            tls: self.server.tls,
            auth: SignIn {
                username: self.username.clone(),
                credential: credential.session().map_err(ProtoError::from)?,
                sasl: self.sasl.clone(),
            },
            // The envelope, never the message's headers, which leave out who is in `Bcc`.
            mail_from: letter.mail_from.clone(),
            recipients: letter.rcpt_to.clone(),
            receipt: receipt(letter.delivery),
            message: letter.raw.clone(),
        })
    }

    /// Submit on the connection the last message was accepted on, or on a new one where there is
    /// none, or the server has let that one go before it was given all of this message.
    async fn once(&self, letter: &Letter, cancel: &CancellationToken) -> Result<(), Error> {
        let now = self.clock.now();
        let kept = self.heard.lock().await.line.take();
        if let Some(kept) = kept.filter(|(line, _)| line.fresh(now)) {
            match self.on(Some(kept), letter, cancel).await {
                Err(e) if let_go(&e) => {}
                done => return done,
            }
        }
        self.on(None, letter, cancel).await
    }

    /// Submit on `kept`, or on a new connection, and keep the connection once the server has
    /// accepted the message.
    async fn on(
        &self,
        kept: Option<(Line, Open)>,
        letter: &Letter,
        cancel: &CancellationToken,
    ) -> Result<(), Error> {
        let submission = self.submission(letter).await?;
        let (transport, on) = match kept {
            Some((line, on)) => (line.transport, Some(on)),
            None => {
                let Endpoint { host, port, tls } = &self.server;
                let connected = tokio::select! {
                    biased;
                    () = cancel.cancelled() => return Err(Error::Cancelled),
                    connected = Transport::connect(host, *port, *tls) => connected?,
                };
                (connected, None)
            }
        };
        let mut transport = transport;
        let mut session = SmtpSession::open(submission, on);
        let reply = drive(&mut session, &mut transport, cancel).await;
        let mut heard = self.heard.lock().await;
        // Before the answer is looked at: a message refused for its size says what fits.
        if session.extensions().size != SizeLimit::Absent {
            heard.size = session.extensions().size.clone();
        }
        let reply = reply.map_err(|e| match session.handed_over() {
            true => e.after_handing_over(),
            false => e,
        })?;
        // Interrupted, the session may have left something half said.
        if !cancel.is_cancelled() {
            let line = Line {
                transport,
                since: self.clock.now(),
                greeted: true,
            };
            let open = Open {
                extensions: reply.extensions,
                mechanism: reply.mechanism,
            };
            heard.line = Some((line, open));
        }
        Ok(())
    }
}

impl Submit for Smtp {
    /// SMTP says that a message was accepted, and not where a copy was filed.
    fn submit<'a>(
        &'a self,
        letter: Letter,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Option<RemoteRef>, Error>> {
        Box::pin(async move {
            self.tokens.ahead(Token::Sending).await?;
            let first = self.once(&letter, cancel).await;
            let Err(Error::Proto(ProtoError::AuthRejected(said))) = first else {
                return first.map(|()| None);
            };
            match self.tokens.after_refusal(Token::Sending).await? {
                AfterRefusal::TryAgain => match self.once(&letter, cancel).await {
                    Err(Error::Proto(ProtoError::AuthRejected(said))) => {
                        Err(Error::RefusedFresh(said))
                    }
                    done => done.map(|()| None),
                },
                AfterRefusal::StillRefused => Err(Error::RefusedFresh(said)),
                AfterRefusal::NotRenewable => Err(ProtoError::AuthRejected(said).into()),
            }
        })
    }

    fn takes(&self) -> Answer<'_, SizeLimit> {
        Box::pin(async { self.heard.lock().await.size.clone() })
    }

    fn finish(&self) -> Answer<'_, ()> {
        Box::pin(async {
            let kept = self.heard.lock().await.line.take();
            if let Some((line, _)) = kept {
                line.close(b"QUIT\r\n".to_vec()).await;
            }
        })
    }
}

/// The RFC 3461 parameters a request for delivery reports puts on the envelope: a report when the
/// message is delivered and when it fails, never one for a delay, which says only that a server is
/// still trying. Headers rather than the whole message come back, as a report needs only enough to
/// say which message it is about. The session leaves them off, and still submits, when the server
/// does not offer `DSN`.
fn receipt(delivery: DeliveryReport) -> Option<Receipt> {
    match delivery {
        DeliveryReport::Unrequested => None,
        DeliveryReport::Requested => Some(Receipt {
            notify: Notify::On {
                success: true,
                failure: true,
                delay: false,
            },
            ret: Return::Headers,
            envid: None,
        }),
    }
}

/// Whether `e` is a connection that went away, or that the server closed with a 421 (RFC 5321
/// §3.8): what a kept one answers when the server has had enough of it.
fn let_go(e: &Error) -> bool {
    matches!(
        e,
        Error::Net(NetError::Io(_))
            | Error::Proto(ProtoError::UnexpectedEof | ProtoError::Throttled { .. })
    )
}
