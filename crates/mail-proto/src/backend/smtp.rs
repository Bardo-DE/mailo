//! Submission as a [`Backend`].
//!
//! Separate from the incoming backends because it is a separate connection to a separate host.
//! Both `Pop3Backend` and a future `ImapBackend` refuse `ProtoOp::Submit`; the runtime routes it
//! here.

use crate::machine::{Backend, IoReady, Machine, Progress, ProtoError, ProtoOutcome};
use crate::smtp::{Open, SizeLimit, SmtpSession, Submission};
use account_core::AccountId;
use mail_domain::{AccountCaps, DraftId, ProtoOp};
use mail_mime::Posting;

/// Builds a session for one submission.
///
/// Takes a [`Posting`] — envelope *and* bytes — rather than bytes alone. An envelope derived
/// from the message is how a `Bcc` recipient stops being delivered to the moment the headers
/// stop naming them, so the two travel together and the closure supplies only
/// what it alone knows: the host, and the credential.
///
/// A closure for the same reason as POP3's: the backend never holds a password and so cannot
/// leak one.
pub type SubmissionFactory = Box<dyn FnMut(Posting) -> Result<Submission, ProtoError> + Send>;

/// Sends one message per operation.
pub struct SmtpBackend {
    account: AccountId,
    caps: AccountCaps,
    build: SubmissionFactory,
    session: Option<SmtpSession>,
    /// The draft in flight, so the outcome can name what was sent.
    draft: Option<DraftId>,
    /// Whether the staged submission leaves its connection open ([`SmtpBackend::stage_open`]).
    stays: bool,
    /// What an accepted submission that stayed open left its connection with.
    left: Option<Open>,
    /// What the server's last `EHLO` said of `SIZE`, kept past the session so a submission the
    /// server refused still says what it would have taken.
    size: SizeLimit,
}

impl SmtpBackend {
    /// A backend that submits through `build`.
    ///
    /// The [`Posting`] is supplied by the caller rather than built here: it needs the draft,
    /// the identity and the blob store, none of which this crate knows about.
    pub fn new(account: AccountId, caps: AccountCaps, build: SubmissionFactory) -> Self {
        Self {
            account,
            caps,
            build,
            session: None,
            draft: None,
            stays: false,
            left: None,
            size: SizeLimit::Absent,
        }
    }

    /// The account this backend submits for.
    pub fn account(&self) -> AccountId {
        self.account.clone()
    }

    /// Hand over the envelope and bytes for the next [`ProtoOp::Submit`].
    ///
    /// `ProtoOp::Submit` names a `BlobId`, and resolving one means reading the blob store, which
    /// is above this crate. The runtime builds the [`Posting`] and calls this first.
    pub fn stage(&mut self, posting: Posting) -> Result<(), ProtoError> {
        let submission = (self.build)(posting)?;
        self.session = Some(SmtpSession::new(submission));
        self.stays = false;
        Ok(())
    }

    /// [`Self::stage`], for a submission that leaves its connection open once accepted, so the
    /// next can go on it ([`SmtpSession::open`]). `on` is what the one before left it with, when
    /// the connection is that one's.
    pub fn stage_open(&mut self, posting: Posting, on: Option<Open>) -> Result<(), ProtoError> {
        let submission = (self.build)(posting)?;
        self.session = Some(SmtpSession::open(submission, on));
        self.stays = true;
        Ok(())
    }

    /// What the accepted submission left its connection with, when it was staged to stay open.
    /// `None` after one that failed, or said `QUIT`.
    pub fn left_open(&mut self) -> Option<Open> {
        self.left.take()
    }

    /// What the server said of `SIZE` (RFC 1870) in its last `EHLO`: `Absent` when it said
    /// nothing, or no `EHLO` was answered.
    pub fn size_limit(&self) -> &SizeLimit {
        &self.size
    }
}

impl Backend for SmtpBackend {
    fn begin(&mut self, op: ProtoOp) -> Progress<ProtoOutcome> {
        let ProtoOp::Submit { draft, .. } = op else {
            return Progress::Failed(ProtoError::Unsupported(
                "this backend only submits".to_owned(),
            ));
        };
        let Some(session) = self.session.as_mut() else {
            // Staging is a separate step because the bytes come from the blob store. Failing
            // loudly beats sending an empty message.
            return Progress::Failed(ProtoError::Malformed(
                "submission was not staged: call stage() with the message bytes".to_owned(),
            ));
        };
        self.draft = Some(draft);
        match session.start() {
            Progress::Need(needs) => Progress::Need(needs),
            Progress::Done(_) => Progress::Failed(ProtoError::Malformed(
                "session finished before sending anything".to_owned(),
            )),
            Progress::Failed(e) => Progress::Failed(e),
        }
    }

    fn feed(&mut self, ready: IoReady) -> Progress<ProtoOutcome> {
        let Some(session) = self.session.as_mut() else {
            return Progress::Failed(ProtoError::Malformed(
                "bytes arrived with no submission in flight".to_owned(),
            ));
        };
        let progress = session.feed(ready);
        if session.extensions().size != SizeLimit::Absent {
            self.size = session.extensions().size.clone();
        }
        match progress {
            Progress::Need(needs) => Progress::Need(needs),
            Progress::Failed(e) => {
                // Drop the session: a failed submission must not be resumed mid-DATA, and the
                // outbox decides whether to retry from the beginning.
                self.session = None;
                Progress::Failed(e)
            }
            Progress::Done(reply) => {
                self.session = None;
                self.draft = None;
                self.left = self.stays.then_some(Open {
                    extensions: reply.extensions,
                    mechanism: reply.mechanism,
                });
                // `remote: None`: SMTP tells us the message was accepted, not where a copy was
                // filed. On Gmail the server files it in Sent itself and a client APPEND would
                // duplicate it; on POP3 accounts there is no Sent folder at all, and the runtime
                // keeps the copy locally.
                Progress::Done(ProtoOutcome::Submitted { remote: None })
            }
        }
    }

    fn caps(&self) -> &AccountCaps {
        &self.caps
    }
}

// Written by hand: the factory closes over the account's credential, so a derived Debug would
// not compile and making the closure Debug would put a password one `{:?}` from a log.
impl std::fmt::Debug for SmtpBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmtpBackend")
            .field("account", &self.account)
            .field("staged", &self.session.is_some())
            .field("draft", &self.draft)
            .finish()
    }
}
