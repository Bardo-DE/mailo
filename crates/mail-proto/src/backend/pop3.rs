//! POP3 as a [`Backend`]: product operations to a command walk and back to domain values.

use crate::machine::{Backend, IoReady, Machine, Progress, ProtoError, ProtoOutcome};
use crate::pop3::{Pop3Command, Pop3Reply, Pop3Session};
use mail_domain::AccountId;
use mail_domain::{
    AccountCaps, FetchSince, Ingest, MailboxRef, ProtoOp, RemoteRef, SyncCursor, UidValidity,
};

/// What the backend is in the middle of.
///
/// An explicit state rather than flags, so the reply handler can only ever be interpreting a
/// reply to something it actually asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Job {
    Idle,
    /// `CAPA`, to learn whether `TOP` and `PIPELINING` are real.
    Caps,
    /// Map the maildrop: `STAT`, `UIDL`, `LIST`.
    Survey {
        mailbox: MailboxRef,
    },
    /// Headers via `TOP n 0`, one command per message on one connection.
    Headers {
        remotes: Vec<RemoteRef>,
    },
    /// Whole messages via `RETR`, one command per message on one connection.
    Body {
        remotes: Vec<RemoteRef>,
    },
    /// The server's copies removed: each number checked, then `DELE`, then `QUIT`.
    Remove,
}

/// Whether deleting a message here may remove the server's copy too.
///
/// [`ServerCopies::Kept`] unless the account says otherwise (`mail_core::offline::Remove`), which
/// is what POP3 always did: the server keeps every message for as long as nothing else deletes
/// it, and this client keeps its own copy beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ServerCopies {
    /// [`ProtoOp::Destroy`] is answered here alone.
    #[default]
    Kept,
    /// [`ProtoOp::Destroy`] removes the server's copy of each message it names.
    Removable,
}

/// Builds a session for one command walk.
///
/// A closure rather than credentials on the backend: POP3 gives its commands at construction,
/// so the backend would otherwise have to hold the password to build each session. This way it
/// never sees one and therefore cannot leak one.
///
/// **The factory is responsible for authentication.** It prepends whatever the account's
/// `AuthPlan` calls for — `USER`/`PASS`, or `AUTH PLAIN` — before the commands it is handed,
/// because it is the only thing that knows both the mechanism and the credential. The backend
/// asks for `STAT`; what reaches the wire is an authenticated session that then runs `STAT`.
pub type SessionFactory =
    Box<dyn FnMut(Authenticate, Vec<Pop3Command>) -> Result<Pop3Session, ProtoError> + Send + Sync>;

pub use super::Authenticate;

/// Drives [`Pop3Session`] on behalf of an account.
///
/// `Debug` is written by hand because the session factory is a closure holding the account's
/// credential; a derived one would not compile, and making the closure `Debug` would put a
/// password one `{:?}` away from a log.
pub struct Pop3Backend {
    account: AccountId,
    caps: AccountCaps,
    build: SessionFactory,
    session: Option<Pop3Session>,
    job: Job,
    /// `UIDL` and `LIST` collected during a survey, keyed by server message number.
    uidls: Vec<(u32, String)>,
    sizes: Vec<(u32, u64)>,
    /// What [`ProtoOp::Destroy`] does to the server's copy.
    copies: ServerCopies,
}

impl Pop3Backend {
    /// A backend over an already-constructed session.
    ///
    /// The session carries the credentials, which is why it is built by the runtime — this type
    /// never sees a password and so cannot leak one.
    pub fn new(account: AccountId, caps: AccountCaps, build: SessionFactory) -> Self {
        Self {
            account,
            caps,
            build,
            session: None,
            job: Job::Idle,
            uidls: Vec::new(),
            sizes: Vec::new(),
            copies: ServerCopies::Kept,
        }
    }

    /// The same, with the server's copies `copies`: removable for an account that removes them.
    pub fn with_copies(mut self, copies: ServerCopies) -> Self {
        self.copies = copies;
        self
    }

    /// The walk that removes `remotes` from the server: each message's number in the last survey
    /// checked against its UIDL, then `DELE`, and `QUIT`, which is when a POP3 server removes
    /// what was marked (RFC 1939 §6). A message the survey did not list is not there to remove,
    /// and is left out. `None` when none was listed.
    fn removal(&self, remotes: &[RemoteRef]) -> Option<Vec<Pop3Command>> {
        let mut commands = Vec::new();
        for remote in remotes {
            let RemoteRef::Pop { uidl } = remote else {
                continue;
            };
            if let Some(number) = self.number_for(uidl) {
                commands.push(Pop3Command::Check {
                    number,
                    uidl: uidl.clone(),
                });
                commands.push(Pop3Command::Dele(number));
            }
        }
        if commands.is_empty() {
            return None;
        }
        commands.push(Pop3Command::Quit);
        Some(commands)
    }

    /// Everything learned by the last survey: UIDL, size, oldest first.
    ///
    /// The runtime uses this to order the first sync — smallest band first, newest first — which
    /// is the difference between a usable inbox in a minute and one in twenty.
    pub fn surveyed(&self) -> Vec<(String, u64)> {
        self.uidls
            .iter()
            .map(|(number, uidl)| {
                let size = self
                    .sizes
                    .iter()
                    .find(|(n, _)| n == number)
                    .map(|(_, octets)| *octets)
                    .unwrap_or(0);
                (uidl.clone(), size)
            })
            .collect()
    }

    /// One command per message, or `None` if any of them is not in the current survey.
    ///
    /// All-or-nothing: message numbers are session-scoped, so a stale one addresses a different
    /// message, and fetching the wrong message is worse than fetching none.
    fn numbers_for(
        &self,
        remotes: &[RemoteRef],
        command: impl Fn(u32) -> Pop3Command,
    ) -> Option<Vec<Pop3Command>> {
        remotes
            .iter()
            .map(|remote| match remote {
                RemoteRef::Pop { uidl } => self.number_for(uidl).map(&command),
                RemoteRef::Imap { .. } | RemoteRef::Graph { .. } | RemoteRef::Jmap { .. } => None,
            })
            .collect()
    }

    fn number_for(&self, uidl: &str) -> Option<u32> {
        self.uidls
            .iter()
            .find(|(_, u)| u == uidl)
            .map(|(number, _)| *number)
    }

    /// An `Ingest` carrying nothing but a cursor, for operations POP3 answers locally.
    fn empty_ingest(&self, mailbox: MailboxRef) -> Ingest {
        Ingest {
            mailbox,
            // POP3 has no UIDVALIDITY. A UIDL change is detected by diffing the survey against
            // remote_map, not announced by the server.
            validity: UidValidity::Same,
            cursor: Some(SyncCursor::Pop),
            messages: Vec::new(),
            flags: Vec::new(),
            flag_colors: Vec::new(),
            labels: Vec::new(),
            label_names: Vec::new(),
            provider_threads: Vec::new(),
            gone: Vec::new(),
        }
    }

    fn queue(&mut self, auth: Authenticate, commands: Vec<Pop3Command>) -> Progress<ProtoOutcome> {
        let session = match (self.build)(auth, commands) {
            Ok(session) => session,
            Err(e) => return Progress::Failed(e),
        };
        self.session = Some(session);
        let session = self.session.as_mut().expect("just assigned");
        match session.start() {
            Progress::Need(needs) => Progress::Need(needs),
            Progress::Done(_) => Progress::Failed(ProtoError::Malformed(
                "session finished before the backend asked for anything".to_owned(),
            )),
            Progress::Failed(e) => Progress::Failed(e),
        }
    }
}

impl Backend for Pop3Backend {
    fn begin(&mut self, op: ProtoOp) -> Progress<ProtoOutcome> {
        match op {
            ProtoOp::FetchCaps => {
                self.job = Job::Caps;
                // Ask, authenticate, ask again. RFC 2449 permits the two answers to differ, and
                // the second is the one that describes the session we will actually use.
                self.queue(
                    Authenticate::No,
                    vec![
                        Pop3Command::Capa,
                        Pop3Command::User,
                        Pop3Command::Pass,
                        Pop3Command::Capa,
                    ],
                )
            }
            ProtoOp::FetchEnvelopes { mailbox, since } => {
                self.job = Job::Survey {
                    mailbox: mailbox.clone(),
                };
                self.uidls.clear();
                self.sizes.clear();
                // POP3 cannot fetch incrementally: there is no server-side "since". The survey
                // is the whole maildrop either way, and the caller diffs it against remote_map.
                let _ = matches!(since, FetchSince::Beginning);
                self.queue(
                    Authenticate::First,
                    vec![Pop3Command::Stat, Pop3Command::Uidl, Pop3Command::List],
                )
            }
            ProtoOp::FetchHeaders { remotes } => {
                if !self.caps.top.usable() {
                    // Falling back to RETR would silently mark every message read, which is the
                    // exact harm this operation exists to avoid.
                    return Progress::Failed(ProtoError::Unsupported(
                        "TOP is unavailable, and RETR would mark the message read".to_owned(),
                    ));
                }
                let Some(commands) = self.numbers_for(&remotes, |n| Pop3Command::Top(n, 0)) else {
                    return Progress::Failed(ProtoError::Refused {
                        kind: crate::machine::Refusal::Permanent,
                        text: "a message is not in the current survey".to_owned(),
                    });
                };
                self.job = Job::Headers { remotes };
                self.queue(Authenticate::First, commands)
            }
            ProtoOp::FetchBody { remotes } => {
                let Some(commands) = self.numbers_for(&remotes, Pop3Command::Retr) else {
                    return Progress::Failed(ProtoError::Refused {
                        kind: crate::machine::Refusal::Permanent,
                        text: "a message is not in the current survey".to_owned(),
                    });
                };
                self.job = Job::Body { remotes };
                self.queue(Authenticate::First, commands)
            }
            // Everything below has no POP3 representation. Confirming immediately is correct
            // rather than a stub: the local change IS the whole change.
            ProtoOp::SetFlags { .. }
            | ProtoOp::SetFlag { .. }
            | ProtoOp::SetMailbox { .. }
            | ProtoOp::SetLabels { .. }
            | ProtoOp::File { .. }
            | ProtoOp::Copy { .. }
            | ProtoOp::AddKeyword { .. }
            | ProtoOp::Expunge { .. } => {
                self.job = Job::Idle;
                Progress::Done(ProtoOutcome::Applied)
            }
            // Deleted here only, unless the account removes the server's copies. The store keeps
            // the UIDL as destroyed, so the next poll does not download the message again, and the
            // server keeps its copy as it keeps every other message this client has read.
            //
            // Removed, each `DELE` is behind a `UIDL n` that names the message it must be: a POP3
            // message number names a message only within the session that listed it (RFC 1939
            // §7), and a walk's commands are fixed before it connects, so the number is from an
            // earlier session and, after any other client deleted mail, may name another message.
            // Checked, a session that finds that fails before its `QUIT`, and removes nothing.
            ProtoOp::Destroy { remotes } => match self.copies {
                ServerCopies::Kept => {
                    self.job = Job::Idle;
                    Progress::Done(ProtoOutcome::Applied)
                }
                ServerCopies::Removable => match self.removal(&remotes) {
                    None => {
                        self.job = Job::Idle;
                        Progress::Done(ProtoOutcome::Applied)
                    }
                    Some(commands) => {
                        self.job = Job::Remove;
                        self.queue(Authenticate::First, commands)
                    }
                },
            },
            ProtoOp::FetchStructure { .. } | ProtoOp::FetchSections { .. } => {
                // `TOP` takes a line count, not a part: a POP3 message comes whole or not at
                // all, so a large one is simply a large download.
                Progress::Failed(ProtoError::Unsupported(
                    "fetching part of a message over POP3".to_owned(),
                ))
            }
            // A maildrop has no Drafts folder, so a draft's copy has nowhere to be: the draft
            // here is the whole of it. Never queued for a POP3 account; this is the backstop.
            ProtoOp::KeepDraft { .. } | ProtoOp::DropDraft { .. } => {
                self.job = Job::Idle;
                Progress::Done(ProtoOutcome::Applied)
            }
            ProtoOp::FetchFlags { .. } => {
                // POP3 has no flags on the server at all — read and starred live only here — so
                // there is nothing to sweep for and nothing to reconcile.
                self.job = Job::Idle;
                Progress::Done(ProtoOutcome::Applied)
            }
            ProtoOp::ListRemote { mailbox, .. } => {
                // The expunge diff. On POP3 this is the survey: UIDL is the complete list of
                // what the server still holds, and anything in remote_map that is missing from
                // it was deleted elsewhere.
                self.job = Job::Survey {
                    mailbox: mailbox.clone(),
                };
                self.uidls.clear();
                self.sizes.clear();
                self.queue(Authenticate::First, vec![Pop3Command::Uidl])
            }
            ProtoOp::ListFolders => {
                // One implicit maildrop; there is nothing to list.
                self.job = Job::Idle;
                Progress::Done(ProtoOutcome::Applied)
            }
            ProtoOp::Watch { .. } => {
                // POP3 has no push. The runtime polls, so a watch completes at once and the
                // interval lives in AccountCaps::watch.
                self.job = Job::Idle;
                Progress::Done(ProtoOutcome::Woken)
            }
            ProtoOp::Append { .. } | ProtoOp::Submit { .. } => Progress::Failed(
                ProtoError::Unsupported("POP3 cannot store or send a message".to_owned()),
            ),
            // Refused before it is ever queued (`mail_domain::folder::plan`); this is the
            // backstop for a row that got into the outbox some other way.
            ProtoOp::Folder(_) => Progress::Failed(ProtoError::Unsupported(
                "POP3 has one mailbox; it has no folders to change".to_owned(),
            )),
        }
    }

    fn feed(&mut self, ready: IoReady) -> Progress<ProtoOutcome> {
        let Some(session) = self.session.as_mut() else {
            return Progress::Failed(ProtoError::Malformed(
                "bytes arrived with no session in flight".to_owned(),
            ));
        };
        let replies = match session.feed(ready) {
            Progress::Need(needs) => return Progress::Need(needs),
            Progress::Failed(e) => return Progress::Failed(e),
            Progress::Done(replies) => replies,
        };

        match std::mem::replace(&mut self.job, Job::Idle) {
            Job::Idle => Progress::Failed(ProtoError::Malformed(
                "a reply arrived with no operation in flight".to_owned(),
            )),
            Job::Caps => {
                let mut caps = self.caps.clone();
                // Iterating in order means the POST-authentication CAPA wins, which is the
                // whole point of asking twice.
                for reply in &replies {
                    if let Pop3Reply::Capabilities(lines) = reply {
                        caps.top = supported(lines, "TOP");
                        caps.pipelining = supported(lines, "PIPELINING");
                    }
                    // CAPA answered -ERR leaves both Absent, which is the honest reading: an
                    // old server that does not implement CAPA may still implement TOP, but we
                    // will not find out by guessing.
                }
                self.caps = caps.clone();
                Progress::Done(ProtoOutcome::Caps(Box::new(caps)))
            }
            Job::Survey { mailbox } => {
                for reply in &replies {
                    match reply {
                        Pop3Reply::Uidl(rows) => {
                            self.uidls = rows.iter().map(|r| (r.number, r.uidl.clone())).collect();
                        }
                        Pop3Reply::List(rows) => {
                            self.sizes = rows.iter().map(|r| (r.number, r.octets)).collect();
                        }
                        _ => {}
                    }
                }
                Progress::Done(ProtoOutcome::Ingested(Box::new(self.empty_ingest(mailbox))))
            }
            Job::Headers { remotes } => {
                let bodies: Vec<Vec<u8>> = replies
                    .iter()
                    .filter_map(|reply| match reply {
                        Pop3Reply::Headers(bytes) => Some(bytes.clone()),
                        _ => None,
                    })
                    .collect();
                Progress::Done(ProtoOutcome::Fetched {
                    // POP3 has no server-side flags; read and starred live only here.
                    flags: Vec::new(),
                    flag_colors: Vec::new(),
                    label_names: Vec::new(),
                    items: remotes.into_iter().zip(bodies).collect(),
                })
            }
            // Every `DELE` was accepted and `QUIT` answered: the server has removed them.
            Job::Remove => Progress::Done(ProtoOutcome::Applied),
            Job::Body { remotes } => {
                // Parsing into a Message needs ids the protocol cannot supply, so the raw bytes
                // go back and the runtime assembles. That keeps `mail_domain::mime` out of this crate and
                // the blob store out of its knowledge entirely.
                let bodies: Vec<Vec<u8>> = replies
                    .iter()
                    .filter_map(|reply| match reply {
                        Pop3Reply::Retrieved(bytes) => Some(bytes.clone()),
                        _ => None,
                    })
                    .collect();
                Progress::Done(ProtoOutcome::Fetched {
                    // POP3 has no server-side flags; read and starred live only here.
                    flags: Vec::new(),
                    flag_colors: Vec::new(),
                    label_names: Vec::new(),
                    items: remotes.into_iter().zip(bodies).collect(),
                })
            }
        }
    }

    fn caps(&self) -> &AccountCaps {
        &self.caps
    }

    fn surveyed(&self) -> Vec<(RemoteRef, u64)> {
        self.uidls
            .iter()
            .map(|(number, uidl)| {
                let size = self
                    .sizes
                    .iter()
                    .find(|(n, _)| n == number)
                    .map(|(_, octets)| *octets)
                    .unwrap_or(u64::MAX);
                (RemoteRef::Pop { uidl: uidl.clone() }, size)
            })
            .collect()
    }
}

/// Whether a `CAPA` listing advertises `name`.
///
/// Advertisement only. `AccountCaps::Supported::Withdrawn` is for what we observe afterwards,
/// and nothing here may set it — a capability is withdrawn by misbehaviour, not by a re-read.
fn supported(lines: &[String], name: &str) -> mail_domain::Supported {
    let present = lines
        .iter()
        .any(|line| line.split_whitespace().next() == Some(name));
    if present {
        mail_domain::Supported::Yes
    } else {
        mail_domain::Supported::Absent
    }
}

/// The account this backend serves.
impl Pop3Backend {
    pub fn account(&self) -> AccountId {
        self.account.clone()
    }
}

impl std::fmt::Debug for Pop3Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pop3Backend")
            .field("account", &self.account)
            .field("job", &self.job)
            .field("surveyed", &self.uidls.len())
            .field("session", &self.session.is_some())
            .finish()
    }
}
