//! An IMAP account, one question at a time: an [`Ask`] in, what it [`Told`] out.
//!
//! Submission is not here: it is a connection to another host, with a session of its own
//! ([`crate::SmtpSession`]).

mod ask;
mod quota;
mod search;

pub use ask::{Ask, FetchSince, Moved, Resync, Told};
pub use quota::Quota;
pub use search::{Found, Searching};

use super::folders::{already_so, archive, folder_commands, listing, roles};
use crate::imap::{Access, ImapCommand, ImapSession, Resume};
use crate::machine::{IoReady, Machine, Progress, ProtoError};
use mail_domain::AccountId;
use mail_domain::{
    AccountCaps, ArchiveMeans, Condstore, ExpungeMeans, FolderWork, Ingest, MailboxRef,
    MailboxRole, Membership, MoveExt, PartTree, RemoteRef, ReplyMark, ServerLabels, ServerThreads,
    SyncCursor, SystemFlag, UidValidity, WatchMode,
};
use std::collections::BTreeSet;
use std::time::Duration;

/// How often a server with no `IDLE` is asked for new mail.
const UNPUSHED: Duration = Duration::from_secs(300);

/// Builds a session for one command walk, owning the credential so the backend never sees it.
///
/// Takes [`Authenticate`] for the same reason POP3's does: the factory is the only thing holding
/// the credential and therefore the only thing that can know whether this account logs in with a
/// password or a bearer token. This backend used to name `AUTHENTICATE XOAUTH2` itself, at eleven
/// call sites, which meant password IMAP could not work through it at all however well the
/// session supported `LOGIN` — and every non-Gmail server is password IMAP.
pub type SessionFactory =
    Box<dyn FnMut(Authenticate, Vec<ImapCommand>) -> Result<ImapSession, ProtoError> + Send + Sync>;

pub use super::Authenticate;

/// What the backend is in the middle of.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Job {
    Idle,
    Caps {
        at: jiff::Timestamp,
    },
    Folders,
    Envelopes {
        mailbox: MailboxRef,
    },
    Flags {
        mailbox: MailboxRef,
    },
    Listing {
        mailbox: MailboxRef,
    },
    Resyncing {
        mailbox: MailboxRef,
        since: Resync,
    },
    Fetch {
        remotes: Vec<RemoteRef>,
    },
    Structure {
        remotes: Vec<RemoteRef>,
    },
    Sections {
        remote: RemoteRef,
    },
    Applied,
    /// A move of `remotes` into `target`, whose answer may say where each landed.
    Moving {
        remotes: Vec<RemoteRef>,
        target: String,
    },
    /// A copy of `remotes` into `target`, whose answer may say where each copy landed.
    Copying {
        remotes: Vec<RemoteRef>,
        target: String,
    },
    /// An upload into `mailbox`, whose completion may say where it landed.
    Appending {
        mailbox: String,
    },
    /// An upload of a draft's copy into `mailbox`, between two searches for its `Message-ID`.
    Keeping {
        mailbox: String,
    },
    ListingDrafts {
        mailbox: MailboxRef,
    },
    DescribingDrafts {
        remotes: Vec<RemoteRef>,
    },
    Watching,
    /// A change to the set of mailboxes, kept so a refusal that says the change has already
    /// happened can be recognised as success.
    Folder(FolderWork),
}

/// Drives [`ImapSession`] on behalf of an account.
pub struct ImapBackend {
    account: AccountId,
    caps: AccountCaps,
    build: SessionFactory,
    session: Option<ImapSession>,
    /// What the last envelope walk found on the server: every UID, with its size.
    ///
    /// Held because the runtime asks for it through [`ImapBackend::surveyed`] after the walk, for
    /// the same reason POP3 does — on a first sync the store knows nothing, so "what should I
    /// fetch" cannot be answered by asking the store.
    survey: Vec<(RemoteRef, u64)>,
    job: Job,
    /// What the last session left its connection with, when it finished cleanly.
    left: Option<Resume>,
    /// Whether the next operation goes on that connection ([`ImapBackend::resume`]).
    resuming: bool,
    /// What the operation under way resumes from, until its session is built.
    going_on: Option<Resume>,
}

impl ImapBackend {
    pub fn new(account: AccountId, caps: AccountCaps, build: SessionFactory) -> Self {
        Self {
            account,
            caps,
            build,
            session: None,
            survey: Vec::new(),
            job: Job::Idle,
            left: None,
            resuming: false,
            going_on: None,
        }
    }

    pub fn account(&self) -> AccountId {
        self.account.clone()
    }

    fn queue(&mut self, commands: Vec<ImapCommand>) -> Progress<Told> {
        self.queue_as(Authenticate::First, commands)
    }

    fn queue_as(&mut self, auth: Authenticate, mut commands: Vec<ImapCommand>) -> Progress<Told> {
        // Resumed, the connection is signed in already, and signing in twice is refused.
        let going_on = self.going_on.take();
        let going_on_is_new = going_on.is_none();
        let auth = match going_on {
            Some(_) => Authenticate::No,
            None => auth,
        };
        // Compressed on a connection this operation signs in on, when the server offers it. A
        // connection gone on from keeps what it was given.
        if going_on_is_new && auth != Authenticate::No {
            commands.insert(0, ImapCommand::Compress);
        }
        let session = match (self.build)(auth, commands) {
            Ok(session) => session,
            Err(e) => return Progress::Failed(e),
        };
        let session = match going_on {
            Some(from) => session.resuming(from),
            None => session,
        };
        self.session = Some(session);
        match self.session.as_mut().expect("just assigned").start() {
            Progress::Need(needs) => Progress::Need(needs),
            Progress::Done(_) => Progress::Failed(ProtoError::Malformed(
                "session finished before doing anything".to_owned(),
            )),
            Progress::Failed(e) => Progress::Failed(e),
        }
    }

    /// Select a mailbox read-only unless the walk needs to change something.
    ///
    /// `EXAMINE` rather than `SELECT` wherever possible: a read-only selection cannot set
    /// `\Recent` or implicitly expunge, and fetching should never have a side effect.
    /// Whether the server keeps keywords on its messages, and may be given ours: a server whose
    /// `PERMANENTFLAGS` lists `\*` and whose account keeps its labels there
    /// ([`ServerLabels::Keywords`]). Not Gmail, whose keywords come back as labels of its own
    /// (a flag colour's bits would show as labels there); not a server that may refuse a
    /// keyword, or keep it for the session and lose it. Where it is not, none is written and
    /// none is read for a meaning.
    fn keeps_keywords(&self) -> bool {
        matches!(self.caps.labels, ServerLabels::Keywords)
    }

    /// Labels by name, as keywords on `remotes`: each name's keyword added or taken away. A
    /// name with no keyword is a label kept here alone, and is left out.
    fn store_label_keywords(
        &mut self,
        remotes: &[RemoteRef],
        add: &[String],
        remove: &[String],
    ) -> Progress<Told> {
        let keywords = |names: &[String]| -> Vec<String> {
            names
                .iter()
                .filter_map(|name| mail_domain::label_keyword(name))
                .collect()
        };
        let (add, remove) = (keywords(add), keywords(remove));
        let Some(set) = uid_set(remotes).filter(|_| !add.is_empty() || !remove.is_empty()) else {
            return Progress::Done(Told::Applied);
        };
        let mailbox = mailbox_of(remotes, self.account.clone());
        let mut commands = vec![Self::select(&mailbox, Access::ReadWrite)];
        if !add.is_empty() {
            commands.push(ImapCommand::UidStore {
                set: set.clone(),
                what: format!("+FLAGS ({})", add.join(" ")),
                tolerate: false,
            });
        }
        if !remove.is_empty() {
            commands.push(ImapCommand::UidStore {
                set,
                what: format!("-FLAGS ({})", remove.join(" ")),
                tolerate: false,
            });
        }
        self.job = Job::Applied;
        self.queue(commands)
    }

    /// Each surveyed message's flag colour, where the server keeps keywords to say it with.
    fn flag_colors(&self, rows: &[Surveyed]) -> Vec<(RemoteRef, mail_domain::Hue)> {
        if !self.keeps_keywords() {
            return Vec::new();
        }
        rows.iter()
            .map(|row| (row.remote.clone(), row.hue))
            .collect()
    }

    /// Whether each surveyed message has each reply mark. `\Answered` is a system flag, said
    /// either way. `$Forwarded` is a keyword: seen, it is there; not seen, it is gone only
    /// where the server keeps keywords, and otherwise what is held here stands.
    fn reply_marks(&self, rows: &[Surveyed]) -> Vec<(RemoteRef, ReplyMark, Membership)> {
        let said = |there: bool| match there {
            true => Membership::In,
            false => Membership::Out,
        };
        rows.iter()
            .flat_map(|row| {
                let forwarded = row
                    .keywords
                    .iter()
                    .any(|keyword| keyword.eq_ignore_ascii_case(FORWARDED));
                let kept = forwarded || self.caps.labels != ServerLabels::LocalOnly;
                [
                    Some((row.remote.clone(), ReplyMark::Replied, said(row.answered))),
                    kept.then(|| (row.remote.clone(), ReplyMark::Forwarded, said(forwarded))),
                ]
            })
            .flatten()
            .collect()
    }

    /// Each surveyed message's labels, read from its keywords, where labels are keywords. Every
    /// message, those with none included: the list is complete, and a message with no keyword
    /// left has had its last label taken away.
    fn keyword_labels(&self, rows: &[Surveyed]) -> Vec<(RemoteRef, Vec<String>)> {
        if !matches!(self.caps.labels, ServerLabels::Keywords) {
            return Vec::new();
        }
        rows.iter()
            .map(|row| {
                let names = row
                    .keywords
                    .iter()
                    .filter_map(|keyword| mail_domain::keyword_label(keyword))
                    .map(|(name, _)| name)
                    .collect();
                (row.remote.clone(), names)
            })
            .collect()
    }

    fn select(mailbox: &MailboxRef, access: Access) -> ImapCommand {
        ImapCommand::Select {
            mailbox: mailbox.path.clone(),
            access,
            qresync: None,
        }
    }

    /// Whether the folder at `path` is the server's Trash or Spam.
    fn is_binned(&self, path: &str) -> bool {
        [MailboxRole::Trash, MailboxRole::Spam]
            .into_iter()
            .filter_map(|role| self.caps.folders.path(role))
            .any(|binned| same_folder(binned, path))
    }

    /// Move `set` out of `source` into `target`.
    ///
    /// `MOVE` where the server has it (RFC 6851): atomic, and names no flag.
    ///
    /// Without it, as iCloud's is, what RFC 6851 §3.3 says a move is: `UID COPY`, then `\Deleted`
    /// and `UID EXPUNGE` of those same UIDs. The original goes only once the server has said the
    /// copy is made: a refused copy ends the walk. A message this leaves marked `\Deleted` and not
    /// expunged, the connection gone in between, is unmarked before it is copied again, or its copy
    /// would carry the mark. Without `UIDPLUS` there is no expunging one message and not
    /// another's, so there the original stays. Nothing is sent to a folder that was renumbered
    /// since the UIDs were given.
    ///
    /// On Gmail only by `MOVE`, out of Trash or Spam: its `EXPUNGE` may destroy, and filing there
    /// is labels ([`ArchiveMeans::DropInbox`]).
    ///
    /// Either way the answer is [`Told::Moved`], naming where each message landed when
    /// the server said (`COPYUID`), so the next operation on it is sent there and not to a UID
    /// that no longer holds it.
    fn move_into(
        &mut self,
        source: &MailboxRef,
        remotes: &[RemoteRef],
        set: String,
        target: String,
        marks: Vec<ImapCommand>,
    ) -> Progress<Told> {
        // Already where it is going: nothing to do, and nothing sent. The retry of a move split
        // per mailbox, interrupted after its first part, finds that part's messages in the
        // destination. RFC 6851 and RFC 9051 say nothing of a `MOVE` whose
        // source is its destination, so what a server does with one is its own affair; `COPY`,
        // which stands in where `MOVE` is absent, puts a second copy of the message there.
        if same_folder(&source.path, &target) {
            return Progress::Done(Told::Applied);
        }
        self.job = Job::Moving {
            remotes: remotes
                .iter()
                .filter(|r| matches!(r, RemoteRef::Imap { mailbox, .. } if *mailbox == source.path))
                .cloned()
                .collect(),
            target: target.clone(),
        };
        let select = Self::select(source, Access::ReadWrite);
        let commands = match self.caps.move_ext {
            // Marks are set before the move, so they travel with the message (RFC 6851 §3.3).
            MoveExt::Supported => std::iter::once(select)
                .chain(marks)
                .chain([ImapCommand::UidMove {
                    set,
                    mailbox: target,
                }])
                .collect(),
            MoveExt::Absent => {
                let deleted = |sign: &str| ImapCommand::UidStore {
                    set: set.clone(),
                    what: format!("{sign}FLAGS.SILENT (\\Deleted)"),
                    tolerate: false,
                };
                // What the UIDs were given under: a renumbered folder's name other messages.
                let numbered: BTreeSet<u32> = remotes
                    .iter()
                    .filter_map(|remote| match remote {
                        RemoteRef::Imap { uidvalidity, .. } => Some(*uidvalidity),
                        _ => None,
                    })
                    .collect();
                [ImapCommand::Capability, select]
                    .into_iter()
                    .chain(numbered.into_iter().map(ImapCommand::RequireUidValidity))
                    .chain([deleted("-")])
                    .chain(marks)
                    .chain([
                        ImapCommand::UidCopy {
                            set: set.clone(),
                            mailbox: target,
                        },
                        ImapCommand::EndUnless(vec!["UIDPLUS".to_owned(), "IMAP4rev2".to_owned()]),
                        deleted("+"),
                        ImapCommand::UidExpunge { set: set.clone() },
                    ])
                    .collect()
            }
        };
        self.queue(commands)
    }

    /// Copy `remotes`, all in `source`, into `target` with `UID COPY`, leaving them where they
    /// are.
    ///
    /// Nothing is sent for a copy into the folder it is in: `COPY` would put a second copy of
    /// the message beside it, which nobody asked for.
    fn copy_into(
        &mut self,
        source: &MailboxRef,
        remotes: &[RemoteRef],
        set: String,
        target: String,
    ) -> Progress<Told> {
        if same_folder(&source.path, &target) {
            return Progress::Done(Told::Applied);
        }
        self.job = Job::Copying {
            remotes: remotes
                .iter()
                .filter(|r| matches!(r, RemoteRef::Imap { mailbox, .. } if *mailbox == source.path))
                .cloned()
                .collect(),
            target: target.clone(),
        };
        self.queue(vec![
            Self::select(source, Access::ReadOnly),
            ImapCommand::UidCopy {
                set,
                mailbox: target,
            },
        ])
    }

    /// Delete `remotes` for good: the user's "Delete forever", from Trash or Spam.
    ///
    /// `ExpungeMeans::Forbidden` still holds everywhere else, so this checks what that setting
    /// cannot: every address is in one folder, and that folder is the account's Trash or Spam by
    /// the server's own listing. Then, on one connection, `CAPABILITY` so the session knows
    /// what the server offers once signed in, `SELECT`, a check that the mailbox still has the
    /// `UIDVALIDITY` the UIDs were given under, `UID STORE +FLAGS.SILENT (\Deleted)` and
    /// `UID EXPUNGE` of the same set (RFC 4315 §2.1).
    ///
    /// Without `UIDPLUS` (or IMAP4rev2, where `UID EXPUNGE` is part of the base protocol, RFC
    /// 9051 §6.4.9) nothing is sent, and the refusal says so. The only way left would be a bare
    /// `EXPUNGE`, which removes every message marked `\Deleted` in the mailbox, including ones
    /// another client marked and meant to keep until it expunged them itself.
    fn destroy(&mut self, remotes: &[RemoteRef]) -> Progress<Told> {
        let mut held: Vec<(&str, u32, u32)> = Vec::new();
        for remote in remotes {
            match remote {
                RemoteRef::Imap {
                    mailbox,
                    uidvalidity,
                    uid,
                } => held.push((mailbox, *uidvalidity, *uid)),
                RemoteRef::Pop { .. } | RemoteRef::Graph { .. } | RemoteRef::Jmap { .. } => {
                    return Progress::Failed(ProtoError::Malformed(format!(
                        "{remote:?} is not an IMAP address"
                    )));
                }
            }
        }
        let Some(&(path, uidvalidity, _)) = held.first() else {
            return Progress::Done(Told::Applied);
        };
        // The engine splits per mailbox; a set that still spans two would expunge
        // one mailbox's UIDs in the other.
        if held
            .iter()
            .any(|(m, v, _)| !same_folder(m, path) || *v != uidvalidity)
        {
            return Progress::Failed(ProtoError::Malformed(
                "one deletion named UIDs from more than one mailbox".to_owned(),
            ));
        }
        match self.caps.folders.role(path) {
            Some(MailboxRole::Trash | MailboxRole::Spam) => {}
            _ => {
                return Progress::Failed(ProtoError::Unsupported(format!(
                    "deleting forever outside Trash and Spam: {path} is neither, so nothing \
                     was deleted"
                )));
            }
        }
        let set = held
            .iter()
            .map(|(_, _, uid)| uid.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let mailbox = MailboxRef {
            account: self.account.clone(),
            path: path.to_owned(),
        };
        self.job = Job::Applied;
        self.queue(vec![
            ImapCommand::Capability,
            Self::select(&mailbox, Access::ReadWrite),
            ImapCommand::RequireUidValidity(uidvalidity),
            ImapCommand::RequireCapability(vec!["UIDPLUS".to_owned(), "IMAP4rev2".to_owned()]),
            ImapCommand::UidStore {
                set: set.clone(),
                what: "+FLAGS.SILENT (\\Deleted)".to_owned(),
                tolerate: false,
            },
            ImapCommand::UidExpunge { set },
        ])
    }

    /// Why nothing in the folder at `path` is marked for removal or uploaded as a draft: it
    /// must be the one the server lists as Drafts, as Trash or Spam must be for a deletion
    /// forever.
    fn outside_drafts(&self, path: &str) -> Option<Progress<Told>> {
        (self.caps.folders.role(path) != Some(MailboxRole::Drafts)).then(|| {
            Progress::Failed(ProtoError::Unsupported(format!(
                "keeping a draft outside the Drafts folder: the server does not list {path} as \
                 Drafts, so nothing was sent"
            )))
        })
    }

    /// Put `raw`, the copy of the draft whose `Message-ID` is `message_id`, in the Drafts
    /// folder at `mailbox` ([`Ask::KeepDraft`]).
    ///
    /// On one connection: `CAPABILITY`, so the session knows what the server offers once signed
    /// in; `SELECT`; a `UID SEARCH` for the copies with that id; the `APPEND`; and the same
    /// search again. A server need not say where an upload landed (`APPENDUID`); where it does
    /// not, the one message the second search found and the first did not is it. Nothing is
    /// removed here: a copy is removed once another is confirmed ([`Ask::RemoveDraft`]).
    fn keep_draft(
        &mut self,
        mailbox: &MailboxRef,
        message_id: &str,
        raw: Vec<u8>,
    ) -> Progress<Told> {
        if let Some(refused) = self.outside_drafts(&mailbox.path) {
            return refused;
        }
        let Some(search) = draft_search(message_id) else {
            return unfit(message_id);
        };
        let criteria = format!("UNDELETED {search}");
        self.job = Job::Keeping {
            mailbox: mailbox.path.clone(),
        };
        let mut commands = vec![ImapCommand::Capability];
        commands.extend(self.labelled_drafts_need());
        commands.extend([
            Self::select(mailbox, Access::ReadWrite),
            ImapCommand::UidSearch {
                criteria: criteria.clone(),
            },
            ImapCommand::Append {
                mailbox: mailbox.path.clone(),
                flags: [SystemFlag::Draft, SystemFlag::Seen]
                    .iter()
                    .map(|f| wire_flag(*f).to_owned())
                    .collect(),
                date: None,
                raw,
            },
            ImapCommand::UidSearch { criteria },
        ]);
        self.queue(commands)
    }

    /// Where mailboxes are labels (Gmail), an old copy is removed by moving it to Trash and
    /// destroying it there, which takes `UIDPLUS` and `MOVE`: without both, nothing is uploaded
    /// or listed. A walk stopped by this has changed nothing.
    fn labelled_drafts_need(&self) -> Vec<ImapCommand> {
        if !matches!(self.caps.archive, ArchiveMeans::DropInbox) {
            return Vec::new();
        }
        ["UIDPLUS", "MOVE"]
            .map(|needed| {
                ImapCommand::RequireCapability(vec![needed.to_owned(), "IMAP4rev2".to_owned()])
            })
            .to_vec()
    }

    /// Every draft in the folder at `mailbox`, by its address alone ([`Ask::ListDrafts`]): it
    /// is asked on every pass, and most of what it finds is already known.
    ///
    /// Only what is flagged `\Draft`: another in the folder may be a message on its way out. Where
    /// mailboxes are labels (Gmail) all it holds are drafts, and one written on Gmail's site has no
    /// such flag: passed over it would look deleted, and the draft here would go with it.
    fn list_drafts(&mut self, mailbox: MailboxRef) -> Progress<Told> {
        if let Some(refused) = self.outside_drafts(&mailbox.path) {
            return refused;
        }
        let needed = self.labelled_drafts_need();
        let criteria = match self.caps.archive {
            ArchiveMeans::DropInbox => "UNDELETED",
            ArchiveMeans::MoveToFolder(_) | ArchiveMeans::LocalOnly => "UNDELETED DRAFT",
        };
        let mut commands = Vec::new();
        if !needed.is_empty() {
            commands.push(ImapCommand::Capability);
            commands.extend(needed);
        }
        commands.push(Self::select(&mailbox, Access::ReadOnly));
        commands.push(ImapCommand::UidSearch {
            criteria: criteria.to_owned(),
        });
        self.job = Job::ListingDrafts { mailbox };
        self.queue(commands)
    }

    /// The `Message-ID` header of each of `remotes` ([`Ask::DescribeDrafts`]).
    fn describe_drafts(&mut self, remotes: Vec<RemoteRef>) -> Progress<Told> {
        let (
            Some(RemoteRef::Imap {
                mailbox: path,
                uidvalidity,
                ..
            }),
            Some(set),
        ) = (remotes.first(), uid_set(&remotes))
        else {
            return Progress::Done(Told::DraftHeaders(Vec::new()));
        };
        if let Some(refused) = self.outside_drafts(path) {
            return refused;
        }
        let mailbox = MailboxRef {
            account: self.account.clone(),
            path: path.clone(),
        };
        let uidvalidity = *uidvalidity;
        self.job = Job::DescribingDrafts { remotes };
        self.queue(vec![
            Self::select(&mailbox, Access::ReadOnly),
            ImapCommand::RequireUidValidity(uidvalidity),
            ImapCommand::UidFetch {
                set,
                items: "(UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])".to_owned(),
            },
        ])
    }

    /// Mark the one copy at `remote` `\Deleted` and expunge it alone ([`Ask::RemoveDraft`]).
    ///
    /// Without `UIDPLUS` (or IMAP4rev2) it is marked and not expunged, and the walk still
    /// succeeds: it is this client's to have removed, a listing passes over it, and it is left
    /// for the server or a client that expunges the folder. A bare `EXPUNGE` would take other
    /// clients' `\Deleted` mail with it.
    fn remove_draft(&mut self, remote: &RemoteRef) -> Progress<Told> {
        let RemoteRef::Imap {
            mailbox: path,
            uidvalidity,
            uid,
        } = remote
        else {
            return Progress::Failed(ProtoError::Unsupported(
                "only an IMAP reference names a draft's copy over IMAP".to_owned(),
            ));
        };
        if let Some(refused) = self.outside_drafts(path) {
            return refused;
        }
        let mailbox = MailboxRef {
            account: self.account.clone(),
            path: path.clone(),
        };
        self.job = Job::Applied;
        self.queue(vec![
            ImapCommand::Capability,
            Self::select(&mailbox, Access::ReadWrite),
            ImapCommand::RequireUidValidity(*uidvalidity),
            ImapCommand::UidSearch {
                criteria: format!("UID {uid} DRAFT"),
            },
            ImapCommand::UidStoreFound {
                what: "+FLAGS.SILENT (\\Deleted)".to_owned(),
            },
            ImapCommand::UidExpungeFound,
        ])
    }

    /// Move the one copy at `remote` into the Trash at `trash` ([`Ask::TrashDraft`]).
    fn trash_draft(&mut self, remote: &RemoteRef, trash: String) -> Progress<Told> {
        let RemoteRef::Imap {
            mailbox: path,
            uidvalidity,
            uid,
        } = remote
        else {
            return Progress::Failed(ProtoError::Unsupported(
                "only an IMAP reference names a draft's copy over IMAP".to_owned(),
            ));
        };
        if let Some(refused) = self.outside_drafts(path) {
            return refused;
        }
        let mailbox = MailboxRef {
            account: self.account.clone(),
            path: path.clone(),
        };
        let mut commands = vec![ImapCommand::Capability];
        commands.extend(self.labelled_drafts_need());
        commands.extend([
            Self::select(&mailbox, Access::ReadWrite),
            ImapCommand::RequireUidValidity(*uidvalidity),
            ImapCommand::UidMove {
                set: uid.to_string(),
                mailbox: trash.clone(),
            },
        ]);
        self.job = Job::Moving {
            remotes: vec![remote.clone()],
            target: trash,
        };
        self.queue(commands)
    }

    /// Remove every copy of the draft whose `Message-ID` is `message_id` from the Drafts folder
    /// at `mailbox` ([`Ask::DropDraft`]), found by that id, and never a message not flagged a
    /// draft. Marked and expunged as [`ImapBackend::remove_draft`] does.
    fn drop_drafts(&mut self, mailbox: &MailboxRef, message_id: &str) -> Progress<Told> {
        if let Some(refused) = self.outside_drafts(&mailbox.path) {
            return refused;
        }
        let Some(criteria) = draft_search(message_id) else {
            return unfit(message_id);
        };
        self.job = Job::Applied;
        self.queue(vec![
            ImapCommand::Capability,
            Self::select(mailbox, Access::ReadWrite),
            ImapCommand::UidSearch { criteria },
            ImapCommand::UidStoreFound {
                what: "+FLAGS.SILENT (\\Deleted)".to_owned(),
            },
            ImapCommand::UidExpungeFound,
        ])
    }

    /// One `UID FETCH` over a batch, on one authenticated connection.
    ///
    /// A batch rather than one message per operation: a connection authenticates once and then
    /// serves many commands, and a fetch per connection would be thousands of them.
    fn fetch(&mut self, remotes: Vec<RemoteRef>, items: &str) -> Progress<Told> {
        let Some(set) = uid_set(&remotes) else {
            return Progress::Failed(ProtoError::Unsupported(
                "a POP reference cannot be fetched over IMAP".to_owned(),
            ));
        };
        let mailbox = mailbox_of(&remotes, self.account.clone());
        self.job = Job::Fetch { remotes };
        self.queue(vec![
            Self::select(&mailbox, Access::ReadOnly),
            ImapCommand::UidFetch {
                set,
                items: items.to_owned(),
            },
        ])
    }
}

impl ImapBackend {
    /// Whether `op` can go on the connection the last one finished on, greeted and signed in
    /// already, and if so, that the next [`ImapBackend::begin`] is to put it there.
    ///
    /// Asked just before that `begin`, and only of a connection the last one finished on cleanly.
    pub fn resume(&mut self, op: &Ask) -> bool {
        // `ENABLE` is for a connection with no mailbox selected yet (RFC 5161 §3.1), and one
        // an earlier operation used may have one.
        let enables = matches!(
            op,
            Ask::ListRemote { since: Some(_), .. } if self.caps.condstore == Condstore::Qresync
        );
        let can = self
            .left
            .as_ref()
            .or(self.going_on.as_ref())
            .is_some_and(Resume::can_go_on);
        self.resuming = can && !enables;
        self.resuming
    }

    /// The bytes that end, politely, the connection the last one finished on (`LOGOUT`), and it is
    /// forgotten: the next has a new one. `None` when there is nothing to say.
    pub fn farewell(&mut self) -> Option<Vec<u8>> {
        self.resuming = false;
        let left = self.left.take().or_else(|| self.going_on.take())?;
        Some(left.logout())
    }

    /// Begin work on `op`. Called once for each.
    pub fn begin(&mut self, op: Ask) -> Progress<Told> {
        // Only the operation `resume` was asked about goes on the earlier connection; any other
        // has a new one, greeted and signed in afresh. One before it that sent nothing left the
        // connection as it found it.
        let resuming = std::mem::take(&mut self.resuming);
        let left = self.left.take().or_else(|| self.going_on.take());
        self.going_on = left.filter(|_| resuming);
        match op {
            Ask::FetchCaps { at } => {
                self.job = Job::Caps { at };
                // Ask, authenticate, ask again. Gmail's pre-auth list omits CONDSTORE, MOVE and
                // SPECIAL-USE, so believing the first answer reports a far less capable server
                // than it is.
                //
                // Then select the inbox, read-write, for its `PERMANENTFLAGS`: whether the server
                // keeps keywords it has not seen before (`\*`) decides whether labels can be
                // keywords. `EXAMINE` will not do: a read-only mailbox keeps no flags at all, and
                // says so with an empty list.
                self.queue(vec![
                    ImapCommand::Capability,
                    ImapCommand::Capability,
                    Self::select(
                        &MailboxRef {
                            account: self.account.clone(),
                            path: "INBOX".to_owned(),
                        },
                        Access::ReadWrite,
                    ),
                ])
            }
            Ask::ListFolders => {
                self.job = Job::Folders;
                // `LSUB` beside `LIST`, because only it says which mailboxes the user follows,
                // and every server has it; `LIST ... RETURN (SUBSCRIBED)` needs LIST-EXTENDED.
                self.queue(vec![ImapCommand::List, ImapCommand::Lsub])
            }
            Ask::Folder(work) => {
                let commands = folder_commands(&work);
                self.job = Job::Folder(work);
                self.queue(commands)
            }
            Ask::FetchEnvelopes { mailbox, since } => {
                let set = match since {
                    FetchSince::Beginning => "1:*".to_owned(),
                    FetchSince::After { cursor } => match cursor {
                        SyncCursor::Imap { uidnext, .. } => format!("{uidnext}:*"),
                        // Another protocol's cursor on an IMAP mailbox is a caller bug, not a
                        // fetch range.
                        SyncCursor::Pop | SyncCursor::Graph { .. } | SyncCursor::Jmap { .. } => {
                            return Progress::Failed(ProtoError::Malformed(
                                "only an IMAP cursor can resume an IMAP mailbox".to_owned(),
                            ));
                        }
                    },
                };
                self.job = Job::Envelopes {
                    mailbox: mailbox.clone(),
                };
                // Exactly what `parse_fetches` reads, and nothing else.
                //
                // `RFC822.SIZE` is not decoration: the runtime fetches bodies smallest band
                // first, and without a size every message lands in the same band and the order
                // is arrival order again. `ENVELOPE`, `BODYSTRUCTURE`, `INTERNALDATE` and the
                // `X-GM-*` set were all asked for and thrown away — the walk keeps a UID, a size
                // and two flags, and headers arrive later from `BODY.PEEK[HEADER]`. Measured
                // against the local fixture over 22 messages, a third of them multipart with an
                // attachment: 10162 bytes asked for against 922 read, eleven times the response
                // for nothing. On the 2372-message maildrop this client is for, that is about a
                // megabyte per walk, every five minutes, on a campus link.
                //
                // Asking for data is also asking a server to *produce* it, which is a second
                // cost and a second risk: a server can crash generating a BODYSTRUCTURE we
                // would have discarded.
                //
                // `X-GM-LABELS` is asked for because the code that reads it exists, which is the
                // only condition under which asking for something is worth the bytes. So is
                // `X-GM-THRID`, Gmail's own conversation id, which threading joins on.
                // `ENVELOPE`, `BODYSTRUCTURE`, `INTERNALDATE` and the other `X-GM-*` attributes
                // stay out: nothing reads them.
                let mut items = String::from("(UID FLAGS RFC822.SIZE");
                if matches!(self.caps.labels, ServerLabels::Supported) {
                    items.push_str(" X-GM-LABELS");
                }
                if matches!(self.caps.threads, ServerThreads::ProviderId) {
                    items.push_str(" X-GM-THRID");
                }
                items.push(')');
                self.queue(vec![
                    Self::select(&mailbox, Access::ReadOnly),
                    ImapCommand::UidFetch { set, items },
                ])
            }
            Ask::FetchHeaders { remotes } => {
                // BODY.PEEK, never BODY: the peeking form does not set \Seen. This is IMAP's
                // equivalent of POP3's TOP, and fetching headers with BODY would mark every
                // message read as a side effect of populating a list.
                self.fetch(remotes, "(UID FLAGS BODY.PEEK[HEADER])")
            }
            Ask::FetchBody { remotes } => self.fetch(remotes, "(UID BODY.PEEK[])"),
            Ask::FetchStructure { remotes } => {
                let progress = self.fetch(remotes.clone(), "(UID BODYSTRUCTURE)");
                self.job = Job::Structure { remotes };
                progress
            }
            Ask::FetchSections { remote, sections } => {
                // Each name goes into the command line, so each is checked against the grammar
                // rather than trusted: they come from a stored row, which came from a server.
                if sections.is_empty() || !sections.iter().all(|s| is_section(s.as_str())) {
                    return Progress::Failed(ProtoError::Malformed(format!(
                        "not a section list: {sections:?}"
                    )));
                }
                let items = sections
                    .iter()
                    .map(|s| format!("BODY.PEEK[{s}]"))
                    .collect::<Vec<_>>()
                    .join(" ");
                let progress = self.fetch(vec![remote.clone()], &format!("(UID {items})"));
                self.job = Job::Sections { remote };
                progress
            }
            Ask::SetFlags {
                remotes,
                read,
                star,
            } => {
                let Some(set) = uid_set(&remotes) else {
                    return Progress::Done(Told::Applied);
                };
                let mut add = Vec::new();
                let mut remove = Vec::new();
                match read {
                    Some(mail_domain::ReadState::Read) => add.push("\\Seen"),
                    Some(mail_domain::ReadState::Unread) => remove.push("\\Seen"),
                    None => {}
                }
                match star {
                    Some(mail_domain::Star::Starred) => add.push("\\Flagged"),
                    // The colour goes with the flag, as Apple Mail clears it: a star set again
                    // later, by any client, is a red one.
                    Some(mail_domain::Star::Unstarred) => {
                        remove.push("\\Flagged");
                        if self.keeps_keywords() {
                            remove.extend(mail_domain::FLAG_BIT_KEYWORDS);
                        }
                    }
                    None => {}
                }
                let mailbox = mailbox_of(&remotes, self.account.clone());
                let mut commands = vec![Self::select(&mailbox, Access::ReadWrite)];
                if !add.is_empty() {
                    commands.push(ImapCommand::UidStore {
                        set: set.clone(),
                        what: format!("+FLAGS ({})", add.join(" ")),
                        tolerate: false,
                    });
                }
                if !remove.is_empty() {
                    commands.push(ImapCommand::UidStore {
                        set,
                        what: format!("-FLAGS ({})", remove.join(" ")),
                        tolerate: false,
                    });
                }
                self.job = Job::Applied;
                self.queue(commands)
            }
            Ask::SetFlag { remotes, hue } => {
                let Some(set) = uid_set(&remotes) else {
                    return Progress::Done(Told::Applied);
                };
                // A server that keeps no keywords keeps the flag, and the colour stays here.
                let (bits, clear) = if self.keeps_keywords() {
                    hue.flag_keywords()
                } else {
                    (Vec::new(), Vec::new())
                };
                let mailbox = mailbox_of(&remotes, self.account.clone());
                let mut add = vec!["\\Flagged"];
                add.extend(bits);
                let mut commands = vec![
                    Self::select(&mailbox, Access::ReadWrite),
                    ImapCommand::UidStore {
                        set: set.clone(),
                        what: format!("+FLAGS ({})", add.join(" ")),
                        tolerate: false,
                    },
                ];
                if !clear.is_empty() {
                    commands.push(ImapCommand::UidStore {
                        set,
                        what: format!("-FLAGS ({})", clear.join(" ")),
                        tolerate: false,
                    });
                }
                self.job = Job::Applied;
                self.queue(commands)
            }
            Ask::Keyword {
                remotes,
                keyword,
                membership,
            } => {
                // A server that keeps no keywords is not asked to keep `$Forwarded` or
                // `$Phishing`: the mark stays here. `\Answered` is a system flag, which every
                // server keeps.
                let refused = matches!(
                    keyword,
                    mail_domain::Keyword::Forwarded | mail_domain::Keyword::Phishing
                ) && self.caps.labels == ServerLabels::LocalOnly;
                let Some(set) = uid_set(&remotes).filter(|_| !refused) else {
                    return Progress::Done(Told::Applied);
                };
                let mailbox = mailbox_of(&remotes, self.account.clone());
                self.job = Job::Applied;
                // A server whose `PERMANENTFLAGS` has no `\*` may keep the keyword only for
                // the session, or not at all, and still answer OK (RFC 9051 §6.4.6). That is
                // the server's choice to make; the answer is already recorded locally, so the
                // worst case is another client asking its user again.
                self.queue(vec![
                    Self::select(&mailbox, Access::ReadWrite),
                    ImapCommand::UidStore {
                        set,
                        what: format!(
                            "{}FLAGS ({})",
                            match membership {
                                mail_domain::Membership::In => '+',
                                mail_domain::Membership::Out => '-',
                            },
                            keyword_atom(keyword)
                        ),
                        // A report's keyword only informs: a server that refuses it (Exchange
                        // answers `BAD` to one it does not keep) has the move to Junk all the
                        // same, and the message stays reported here.
                        tolerate: keyword == mail_domain::Keyword::Phishing,
                    },
                ])
            }
            Ask::SetLabels {
                remotes,
                add,
                remove,
            } => {
                if matches!(self.caps.labels, ServerLabels::Keywords) {
                    return self.store_label_keywords(&remotes, &add, &remove);
                }
                if !matches!(self.caps.labels, ServerLabels::Supported) {
                    return Progress::Done(Told::Applied);
                }
                let Some(set) = uid_set(&remotes) else {
                    return Progress::Done(Told::Applied);
                };
                let mailbox = mailbox_of(&remotes, self.account.clone());
                let mut commands = vec![Self::select(&mailbox, Access::ReadWrite)];
                if !add.is_empty() {
                    commands.push(ImapCommand::UidStore {
                        set: set.clone(),
                        what: format!("+X-GM-LABELS ({})", quoted_labels(&add)),
                        tolerate: false,
                    });
                }
                if !remove.is_empty() {
                    commands.push(ImapCommand::UidStore {
                        set,
                        what: format!("-X-GM-LABELS ({})", quoted_labels(&remove)),
                        tolerate: false,
                    });
                }
                self.job = Job::Applied;
                self.queue(commands)
            }
            Ask::SetMailbox { remotes, role } => {
                let Some(set) = uid_set(&remotes) else {
                    return Progress::Done(Told::Applied);
                };
                let source = mailbox_of(&remotes, self.account.clone());
                match &self.caps.archive {
                    ArchiveMeans::LocalOnly => Progress::Done(Told::Applied),
                    ArchiveMeans::DropInbox => {
                        // Out of Trash or Spam into the archive or Sent there is no label to
                        // add: archived is no label, and Gmail alone gives `\Sent`, to what it
                        // sent, and keeps it on what is in Trash. Moved to All Mail it is out,
                        // and in Sent if it was sent.
                        if matches!(role, MailboxRole::Archive | MailboxRole::Sent)
                            && self.is_binned(&source.path)
                            && self.caps.move_ext == MoveExt::Supported
                            && let Some(all) = self.caps.folders.path(MailboxRole::Archive)
                        {
                            let all = all.to_owned();
                            return self.move_into(&source, &remotes, set, all, Vec::new());
                        }
                        // Gmail: filing is label membership. Removing \Inbox archives, and
                        // nothing is deleted.
                        self.job = Job::Applied;
                        let mut commands = vec![Self::select(&source, Access::ReadWrite)];
                        if let Some(label) = gmail_label(role) {
                            commands.push(ImapCommand::UidStore {
                                set: set.clone(),
                                what: format!("+X-GM-LABELS ({label})"),
                                tolerate: false,
                            });
                        }
                        // Back to the inbox is `\Inbox` added and nothing taken away. Taking it
                        // away after, as every other role does, removed the label just added,
                        // and the message stayed archived on the server.
                        if role != MailboxRole::Inbox {
                            commands.push(ImapCommand::UidStore {
                                set,
                                what: "-X-GM-LABELS (\\Inbox)".to_owned(),
                                tolerate: false,
                            });
                        }
                        self.queue(commands)
                    }
                    ArchiveMeans::MoveToFolder(archive) => {
                        let Some(target) = role_folder(&self.caps, archive, role) else {
                            // Moving into a guessed name loses the message if the guess is
                            // wrong; refusing undoes the local move and says why.
                            return Progress::Failed(ProtoError::Unsupported(format!(
                                "filing into {role:?}: this server named no folder for it"
                            )));
                        };
                        // The archive folder of a server that has none is made by the first
                        // message put in it, as Apple Mail makes it.
                        let made = role == MailboxRole::Archive
                            && !self.caps.folders.0.iter().any(|(path, _)| *path == target);
                        let marks = if made {
                            vec![
                                ImapCommand::Create {
                                    mailbox: target.clone(),
                                    tolerate: true,
                                },
                                ImapCommand::Subscribe {
                                    mailbox: target.clone(),
                                    tolerate: true,
                                },
                            ]
                        } else {
                            junk_marks(&self.caps, &source.path, role, &set)
                        };
                        self.move_into(&source, &remotes, set, target, marks)
                    }
                }
            }
            Ask::File { remotes, folder } => {
                let Some(set) = uid_set(&remotes) else {
                    return Progress::Done(Told::Applied);
                };
                let source = mailbox_of(&remotes, self.account.clone());
                match &self.caps.archive {
                    ArchiveMeans::LocalOnly => Progress::Done(Told::Applied),
                    // Gmail: the folder is a label. Added, and the inbox's taken away — which
                    // is what its own web client's "Move to" does.
                    ArchiveMeans::DropInbox => {
                        self.job = Job::Applied;
                        self.queue(vec![
                            Self::select(&source, Access::ReadWrite),
                            ImapCommand::UidStore {
                                set: set.clone(),
                                what: format!("+X-GM-LABELS ({})", quoted_labels(&[folder])),
                                tolerate: false,
                            },
                            ImapCommand::UidStore {
                                set,
                                what: "-X-GM-LABELS (\\Inbox)".to_owned(),
                                tolerate: false,
                            },
                        ])
                    }
                    ArchiveMeans::MoveToFolder(_) => {
                        self.move_into(&source, &remotes, set, folder, Vec::new())
                    }
                }
            }
            Ask::Copy { remotes, folder } => {
                let Some(set) = uid_set(&remotes) else {
                    return Progress::Done(Told::Applied);
                };
                let source = mailbox_of(&remotes, self.account.clone());
                match &self.caps.archive {
                    ArchiveMeans::LocalOnly => Progress::Done(Told::Applied),
                    // Gmail: the folder is a label, and a copy into it is the label added. A
                    // `COPY` would do the same, under a UID in a mailbox this client does not
                    // sync; the label is how the folder is listed here.
                    ArchiveMeans::DropInbox => {
                        self.job = Job::Applied;
                        self.queue(vec![
                            Self::select(&source, Access::ReadWrite),
                            ImapCommand::UidStore {
                                set,
                                what: format!("+X-GM-LABELS ({})", quoted_labels(&[folder])),
                                tolerate: false,
                            },
                        ])
                    }
                    ArchiveMeans::MoveToFolder(_) => self.copy_into(&source, &remotes, set, folder),
                }
            }
            Ask::FetchFlags {
                mailbox,
                since_modseq,
            } => {
                self.job = Job::Flags {
                    mailbox: mailbox.clone(),
                };
                let items = match (since_modseq, self.caps.condstore) {
                    (Some(modseq), condstore) if condstore.changedsince() => {
                        format!("(UID FLAGS) (CHANGEDSINCE {modseq})")
                    }
                    // No modseq, or none we trust: a full flag fetch is slow and correct, which
                    // is the right way round to be wrong. Dovecot 2.0.18 froze HIGHESTMODSEQ at
                    // 1 while EXISTS climbed, and trusting that means never seeing another
                    // flag change.
                    _ => "(UID FLAGS)".to_owned(),
                };
                self.queue(vec![
                    Self::select(&mailbox, Access::ReadOnly),
                    ImapCommand::UidFetch {
                        set: "1:*".to_owned(),
                        items,
                    },
                ])
            }
            Ask::ListRemote {
                mailbox,
                since: Some(since),
            } if self.caps.condstore == Condstore::Qresync => {
                // The server says what vanished, so nothing needs listing. `ENABLE` first and
                // on this connection: QRESYNC is per session, and a `SELECT` carrying the
                // parameter without it is a protocol error.
                self.job = Job::Resyncing {
                    mailbox: mailbox.clone(),
                    since,
                };
                self.queue(vec![
                    ImapCommand::Enable("QRESYNC".to_owned()),
                    ImapCommand::Select {
                        mailbox: mailbox.path.clone(),
                        access: Access::ReadOnly,
                        qresync: Some(since),
                    },
                ])
            }
            Ask::ListRemote { mailbox, .. } => {
                self.job = Job::Listing {
                    mailbox: mailbox.clone(),
                };
                // Without QRESYNC — which Gmail does not offer — this is the only way to find
                // what was expunged elsewhere. RFC 7162 says so outright.
                self.queue(vec![
                    Self::select(&mailbox, Access::ReadOnly),
                    ImapCommand::UidSearch {
                        criteria: "ALL".to_owned(),
                    },
                ])
            }
            Ask::Watch {
                mailbox,
                uidnext,
                also,
            } => {
                self.job = Job::Watching;
                let idle = match uidnext {
                    Some(uidnext) => ImapCommand::IdleAfter { uidnext },
                    None => ImapCommand::Idle,
                };
                let notified = !also.is_empty();
                let mut walk = Vec::new();
                // Other mailboxes through NOTIFY, and nothing at all where the server has none:
                // the guard ends the walk as unsupported before a mailbox is selected, which is
                // how the caller learns to watch them another way.
                if notified {
                    walk.push(ImapCommand::RequireCapability(vec!["NOTIFY".to_owned()]));
                }
                walk.push(Self::select(&mailbox, Access::ReadOnly));
                if notified {
                    walk.push(ImapCommand::Notify { mailboxes: also });
                }
                walk.push(idle);
                // The connection may be resumed for the next operation: it is left hearing of
                // nothing it will not read.
                if notified {
                    walk.push(ImapCommand::NotifyNone);
                }
                self.queue(walk)
            }
            Ask::Expunge { .. } => Progress::Failed(ProtoError::Unsupported(
                "expunging is forbidden: Gmail may be configured to delete permanently, and \
                 that setting cannot be read over IMAP"
                    .to_owned(),
            )),
            Ask::Destroy { remotes } => self.destroy(&remotes),
            Ask::Append {
                mailbox,
                flags,
                date,
                raw,
            } => {
                // `Append` is not submission and does not belong with it: it uploads a message
                // into a folder over *this* connection, where `Submit` hands one to an entirely
                // different server. Refusing them together is why a draft composed here never
                // reached the Drafts folder on any other device.
                self.job = Job::Appending {
                    mailbox: mailbox.path.clone(),
                };
                // `CAPABILITY` first, after signing in, so the session knows whether the
                // server takes the literal without a `+` (`LITERAL+`). The list before sign-in
                // is often a subset, so the greeting's cannot be trusted for it.
                self.queue(vec![
                    ImapCommand::Capability,
                    ImapCommand::Append {
                        mailbox: mailbox.path,
                        flags: flags.iter().map(|f| wire_flag(*f).to_owned()).collect(),
                        date,
                        raw,
                    },
                ])
            }
            Ask::KeepDraft {
                mailbox,
                message_id,
                raw,
            } => self.keep_draft(&mailbox, &message_id, raw),
            Ask::ListDrafts { mailbox } => self.list_drafts(mailbox),
            Ask::DescribeDrafts { remotes } => self.describe_drafts(remotes),
            Ask::RemoveDraft { remote } => self.remove_draft(&remote),
            Ask::TrashDraft { remote, trash } => self.trash_draft(&remote, trash),
            Ask::DropDraft {
                mailbox,
                message_id,
            } => self.drop_drafts(&mailbox, &message_id),
        }
    }

    /// Go on with the result of an [`IoNeed`](crate::IoNeed) returned before.
    pub fn feed(&mut self, ready: IoReady) -> Progress<Told> {
        let Some(session) = self.session.as_mut() else {
            return Progress::Failed(ProtoError::Malformed(
                "bytes arrived with no session in flight".to_owned(),
            ));
        };
        let transcript = match session.feed(ready) {
            Progress::Need(needs) => return Progress::Need(needs),
            Progress::Failed(e) => {
                // Whatever the connection is in the middle of now, no operation goes on it.
                self.left = None;
                return match &self.job {
                    // The server refused because what was asked is already true: the folder
                    // exists, or is already gone. That is the outcome the user wanted, and
                    // undoing it here would leave this client disagreeing with the server.
                    Job::Folder(work) if already_so(work, &e) => {
                        self.job = Job::Idle;
                        Progress::Done(Told::Applied)
                    }
                    _ => Progress::Failed(e),
                };
            }
            Progress::Done(transcript) => {
                self.left = Some(Resume {
                    capabilities: transcript.capabilities.clone(),
                    tags: session.tags(),
                    selected: session.selected(),
                    unread: session.take_unread(),
                });
                transcript
            }
        };

        match std::mem::replace(&mut self.job, Job::Idle) {
            Job::Idle => Progress::Failed(ProtoError::Malformed(
                "a transcript arrived with no operation in flight".to_owned(),
            )),
            Job::Caps { at } => {
                let mut caps = self.caps.clone();
                // Whole atoms, not substrings: `contains("MOVE")` is also true of `REMOVE`
                // and `contains("UID")` of `UIDPLUS`. See `imap::has_capability`.
                let seen = |name: &str| crate::imap::has_capability(&transcript.capabilities, name);
                // QRESYNC implies CONDSTORE (RFC 7162 §3.2.3), but a server listing one without
                // the other is misconfigured, and the lesser claim is the safe one to believe.
                caps.condstore = match (seen("CONDSTORE"), seen("QRESYNC")) {
                    (true, true) => Condstore::Qresync,
                    (true, false) => Condstore::Supported,
                    (false, _) => Condstore::Absent,
                };
                caps.move_ext = if seen("MOVE") {
                    MoveExt::Supported
                } else {
                    MoveExt::Absent
                };
                caps.watch = if seen("IDLE") {
                    WatchMode::Idle
                } else {
                    WatchMode::Poll { every: UNPUSHED }
                };
                // Gmail's extensions bring its labels and its own conversation ids.
                let gmail = seen("X-GM-EXT-1");
                caps.labels = if gmail {
                    ServerLabels::Supported
                } else if crate::imap::keeps_new_keywords(&transcript.untagged) {
                    ServerLabels::Keywords
                } else {
                    ServerLabels::LocalOnly
                };
                caps.threads = if gmail {
                    ServerThreads::ProviderId
                } else {
                    ServerThreads::Jwz
                };
                // And Gmail archives by leaving the inbox, however the account was added.
                if gmail {
                    caps.archive = ArchiveMeans::DropInbox;
                }
                // Never inferred from a capability: see ExpungeMeans.
                caps.expunge = ExpungeMeans::Forbidden;
                caps.observed_at = at;
                self.caps = caps.clone();
                Progress::Done(Told::Caps(Box::new(caps)))
            }
            Job::Folders => {
                // One reading of the listing, by `imap-proto`, for both halves: the roles are
                // what the parsed folders say they are for. Scanning the text for them took
                // the name to be whatever stood between the last two quotes, which on a line
                // whose name is an atom — Exchange's `* LIST (\Drafts) "/" Drafts` — is the
                // delimiter, so Drafts was filed as a folder called "/".
                let listed = listing(&transcript.untagged, self.account.clone());
                let mut caps = self.caps.clone();
                caps.folders = roles(&listed);
                caps.archive = archive(&listed, &caps.folders, &caps.archive);
                self.caps = caps.clone();
                Progress::Done(Told::Folders {
                    caps: Box::new(caps),
                    listed,
                })
            }
            Job::Listing { mailbox } => {
                // `UID SEARCH ALL` answers with `* SEARCH 101 102 …`, not with FETCH lines, so
                // this cannot share the envelope arm — which is exactly what it used to do, and
                // why `parse_fetches` found nothing and every expunge sweep concluded that
                // nothing had disappeared.
                //
                // What exists is all this can say. Which of those we *hold* is the store's
                // knowledge, so the runtime does the diff and fills in `gone`.
                let (uidvalidity, uidnext, modseq) = mailbox_state(&transcript.untagged);
                self.survey = parse_search(&transcript.untagged, &mailbox.path, uidvalidity)
                    .into_iter()
                    .map(|remote| (remote, 0))
                    .collect();
                Progress::Done(Told::Ingested(Box::new(Ingest {
                    mailbox,
                    validity: UidValidity::Same,
                    cursor: Some(SyncCursor::Imap {
                        uidvalidity,
                        uidnext,
                        modseq,
                    }),
                    messages: Vec::new(),
                    flags: Vec::new(),
                    flag_colors: Vec::new(),
                    reply_marks: Vec::new(),
                    labels: Vec::new(),
                    label_names: Vec::new(),
                    provider_threads: Vec::new(),
                    gone: Vec::new(),
                })))
            }
            Job::Resyncing { mailbox, since } => {
                let (uidvalidity, uidnext, modseq) = mailbox_state(&transcript.untagged);
                let nothing = Ingest {
                    mailbox: mailbox.clone(),
                    validity: UidValidity::Same,
                    cursor: None,
                    messages: Vec::new(),
                    flags: Vec::new(),
                    flag_colors: Vec::new(),
                    reply_marks: Vec::new(),
                    labels: Vec::new(),
                    label_names: Vec::new(),
                    provider_threads: Vec::new(),
                    gone: Vec::new(),
                };
                // A different UIDVALIDITY and the server ignores the parameter (RFC 7162
                // §3.2.5.2): the mailbox was renumbered, nothing here describes the UIDs held,
                // and the sync pass is what notices a renumbering. Report nothing and leave the
                // cursor where it was, so the next sweep does not resume from a mailbox that no
                // longer exists.
                if uidvalidity != since.uidvalidity {
                    return Progress::Done(Told::Resynced {
                        ingest: Box::new(nothing),
                        vanished: Vec::new(),
                    });
                }
                let changed = parse_fetches(&transcript.untagged, &mailbox.path, uidvalidity);
                Progress::Done(Told::Resynced {
                    ingest: Box::new(Ingest {
                        cursor: Some(SyncCursor::Imap {
                            uidvalidity,
                            uidnext,
                            modseq,
                        }),
                        flag_colors: self.flag_colors(&changed),
                        reply_marks: self.reply_marks(&changed),
                        label_names: self.keyword_labels(&changed),
                        flags: changed
                            .into_iter()
                            .map(|row| (row.remote, row.read, row.star))
                            .collect(),
                        ..nothing
                    }),
                    vanished: parse_vanished(&transcript.untagged),
                })
            }
            Job::Envelopes { mailbox } | Job::Flags { mailbox } => {
                // No `Fetched` here, and that is not laziness: a `Fetched` needs the raw bytes,
                // and an envelope walk deliberately does not fetch them. What this walk learns
                // is what *exists* — every UID, its size and its flags — plus where to resume.
                // Discarding that, which is what this did until an end-to-end test asked an
                // IMAP server for its mail and got an empty mailbox back, leaves the runtime
                // with nothing to fetch and no cursor to fetch it from.
                let mailbox_path = mailbox.path.clone();
                // The mailbox's state first: every reference below is stamped with the
                // UIDVALIDITY it belongs to, because a UID without one names nothing.
                let (uidvalidity, uidnext, modseq) = mailbox_state(&transcript.untagged);
                let seen = parse_fetches(&transcript.untagged, &mailbox_path, uidvalidity);
                self.survey = seen
                    .iter()
                    .map(|row| (row.remote.clone(), row.size))
                    .collect();

                Progress::Done(Told::Ingested(Box::new(Ingest {
                    mailbox,
                    validity: UidValidity::Same,
                    // A survey, so it does move the cursor.
                    cursor: Some(SyncCursor::Imap {
                        uidvalidity,
                        uidnext,
                        modseq,
                    }),
                    messages: Vec::new(),
                    flags: seen
                        .iter()
                        .map(|row| (row.remote.clone(), row.read, row.star))
                        .collect(),
                    flag_colors: self.flag_colors(&seen),
                    reply_marks: self.reply_marks(&seen),
                    labels: Vec::new(),
                    // Only where the server has them. Everywhere else this is empty and the
                    // store does nothing, which is what "labels are local" means on POP3. As
                    // keywords, every message's list, read from its keywords.
                    label_names: match self.caps.labels {
                        ServerLabels::Keywords => self.keyword_labels(&seen),
                        ServerLabels::Supported | ServerLabels::LocalOnly => seen
                            .iter()
                            .filter(|row| !row.labels.is_empty())
                            .map(|row| (row.remote.clone(), row.labels.clone()))
                            .collect(),
                    },
                    provider_threads: seen
                        .iter()
                        .filter_map(|row| Some((row.remote.clone(), row.thread.clone()?)))
                        .collect(),
                    gone: Vec::new(),
                })))
            }
            Job::Fetch { remotes } => {
                // The literal's bytes, not the response's text. Taking the text appended the
                // `)` that closes the FETCH to every message and prepended `* n FETCH (...)`,
                // which a lenient MIME parser accepts in silence; and it arrived through
                // `from_utf8_lossy`, so every 8-bit byte in a message became U+FFFD.
                //
                // A `FETCH` with no literal is skipped rather than guessed at: an untagged
                // response that is not carrying a body has no body to offer.
                //
                // Paired by the UID each response carries, never by position. A server answers
                // a UID FETCH in mailbox order whatever order the set was written in, and skips
                // a UID that no longer exists; zipping the request with the replies gave every
                // message after the first mismatch someone else's headers and body, and moved
                // its `remote_map` row onto that other message.
                let mut bodies: std::collections::HashMap<u32, Vec<u8>> = transcript
                    .untagged
                    .iter()
                    .filter(|u| u.text.contains("FETCH"))
                    .filter_map(|u| {
                        // a UID that is no number is not a fetch answer
                        let uid = after_atom(&protocol_text(u), "UID ")?.parse().ok()?;
                        Some((uid, u.literal()?.to_vec()))
                    })
                    .collect();
                // The same parser the survey uses. The header fetch asks for `FLAGS`, so they
                // are already on the wire; not reading them here is what left every message
                // unread until a later sweep happened to revisit it.
                let rows = parse_fetches(
                    &transcript.untagged,
                    &mailbox_of(&remotes, self.account.clone()).path,
                    uidvalidity_of(&remotes),
                );
                let flag_colors = self.flag_colors(&rows);
                let label_names = self.keyword_labels(&rows);
                let reply_marks = self.reply_marks(&rows);
                let flags = rows
                    .into_iter()
                    .map(|row| (row.remote, row.read, row.star))
                    .collect();
                Progress::Done(Told::Fetched {
                    items: remotes
                        .into_iter()
                        .filter_map(|remote| {
                            let body = bodies.remove(&uid_of(&remote)?)?;
                            Some((remote, body))
                        })
                        .collect(),
                    flags,
                    flag_colors,
                    reply_marks,
                    label_names,
                })
            }
            Job::Structure { remotes } => {
                let mut out = Vec::new();
                for (uid, attrs) in typed_fetches(&transcript.untagged) {
                    let Some(remote) = remotes.iter().find(|r| uid_of(r) == Some(uid)) else {
                        continue;
                    };
                    let tree = attrs.iter().find_map(|a| match a {
                        imap_proto::AttributeValue::BodyStructure(body) => part_tree(body, &[]),
                        _ => None,
                    });
                    if let Some(tree) = tree {
                        out.push((remote.clone(), tree));
                    }
                }
                Progress::Done(Told::Structures(out))
            }
            Job::Sections { remote } => {
                let mut parts = Vec::new();
                for (_, attrs) in typed_fetches(&transcript.untagged) {
                    for attr in attrs {
                        if let imap_proto::AttributeValue::BodySection {
                            section: Some(path),
                            data,
                            ..
                        } = attr
                        {
                            parts.push((
                                section_name(&path),
                                // a part the server sent no data for is empty
                                data.map(|d| d.into_owned()).unwrap_or_default(),
                            ));
                        }
                    }
                }
                Progress::Done(Told::Sections { remote, parts })
            }
            Job::Appending { mailbox } => Progress::Done(Told::Appended {
                remote: transcript
                    .completed
                    .iter()
                    .find_map(|done| appenduid(&done.text))
                    .map(|(uidvalidity, uid)| RemoteRef::Imap {
                        mailbox,
                        uidvalidity,
                        uid,
                    }),
            }),
            Job::Keeping { mailbox } => {
                let said = transcript
                    .completed
                    .iter()
                    .find_map(|done| appenduid(&done.text));
                let landed = said.or_else(|| {
                    let (uidvalidity, ..) = mailbox_state(&transcript.untagged);
                    let uid = newly_found(&transcript.untagged)?;
                    (uidvalidity != 0).then_some((uidvalidity, uid))
                });
                Progress::Done(Told::Appended {
                    remote: landed.map(|(uidvalidity, uid)| RemoteRef::Imap {
                        mailbox,
                        uidvalidity,
                        uid,
                    }),
                })
            }
            Job::ListingDrafts { mailbox } => drafts_listed(&transcript.untagged, &mailbox.path),
            Job::DescribingDrafts { remotes } => drafts_described(&transcript.untagged, remotes),
            Job::Moving { remotes, target } => {
                // Untagged for `UID MOVE`, which sends it before the expunges (RFC 6851 §4.3);
                // in the tagged `OK` for `UID COPY` (RFC 4315 §3).
                let landed = transcript
                    .untagged
                    .iter()
                    .map(|u| u.text.as_str())
                    .chain(transcript.completed.iter().map(|done| done.text.as_str()))
                    .find_map(copyuid);
                Progress::Done(Told::Moved {
                    moved: landed_at(remotes, &target, landed),
                    into: target,
                })
            }
            // In the tagged `OK`, as for a `UID COPY` standing in for a move.
            Job::Copying { remotes, target } => {
                let landed = transcript
                    .completed
                    .iter()
                    .find_map(|done| copyuid(&done.text));
                Progress::Done(Told::Copied(landed_at(remotes, &target, landed)))
            }
            Job::Applied | Job::Folder(_) => Progress::Done(Told::Applied),
            Job::Watching => Progress::Done(Told::Woken),
        }
    }

    /// What the server is believed to support, brought up to date by [`Ask::FetchCaps`] and
    /// [`Ask::ListFolders`].
    pub fn caps(&self) -> &AccountCaps {
        &self.caps
    }

    /// Every address the last [`Ask::FetchEnvelopes`] found, with its size: on a first sync the
    /// store knows nothing, so what to fetch is known only from here.
    pub fn surveyed(&self) -> Vec<(RemoteRef, u64)> {
        self.survey.clone()
    }
}

/// Whether `message_id` can be searched for in a Drafts folder, as one this client gives a
/// draft can: see [`Ask::KeepDraft`].
pub fn fits_draft_search(message_id: &str) -> bool {
    draft_search(message_id).is_some()
}

fn unfit(message_id: &str) -> Progress<Told> {
    Progress::Failed(ProtoError::Malformed(format!(
        "{message_id:?} is not a Message-ID this client gives a draft"
    )))
}

/// Whether `u` is a `* SEARCH` answer.
fn is_search(u: &crate::Untagged) -> bool {
    u.text.trim_start().starts_with("* SEARCH")
}

/// The one UID the second of two searches found and the first did not.
fn newly_found(untagged: &[crate::Untagged]) -> Option<u32> {
    let mut searches: Vec<usize> = untagged
        .iter()
        .filter(|u| is_search(u))
        .map(|u| u.during)
        .collect();
    searches.dedup();
    let [before, after] = searches[..] else {
        return None;
    };
    let found = |during: usize| -> Vec<u32> {
        untagged
            .iter()
            .filter(|u| u.during == during && is_search(u))
            .flat_map(|u| u.text.split_whitespace())
            // the `*` and the word `SEARCH` are not UIDs
            .filter_map(|word| word.parse().ok())
            .collect()
    };
    let before = found(before);
    let new: Vec<u32> = found(after)
        .into_iter()
        .filter(|uid| !before.contains(uid))
        .collect();
    match new[..] {
        [uid] => Some(uid),
        _ => None,
    }
}

/// What [`Ask::ListDrafts`] found, or why it cannot be taken for the whole of the folder: a
/// draft left out would read as one removed elsewhere.
fn drafts_listed(untagged: &[crate::Untagged], mailbox: &str) -> Progress<Told> {
    let (uidvalidity, ..) = mailbox_state(untagged);
    let incomplete = |what: &str| {
        Progress::Failed(ProtoError::Malformed(format!(
            "the listing of {mailbox} did not come whole: {what}"
        )))
    };
    if uidvalidity == 0 {
        return incomplete("no UIDVALIDITY");
    }
    if !untagged.iter().any(is_search) {
        return incomplete("no answer to the search");
    }
    Progress::Done(Told::Drafts {
        uidvalidity,
        listed: parse_search(untagged, mailbox, uidvalidity),
    })
}

/// The headers [`Ask::DescribeDrafts`] asked for, one for each of `remotes`.
fn drafts_described(untagged: &[crate::Untagged], remotes: Vec<RemoteRef>) -> Progress<Told> {
    let mut headers: std::collections::HashMap<u32, Vec<u8>> = untagged
        .iter()
        .filter(|u| u.text.contains("FETCH"))
        .filter_map(|u| {
            // a UID that is no number is not a fetch answer
            let uid = after_atom(&protocol_text(u), "UID ")?.parse().ok()?;
            let header = u.literal()?.to_vec();
            Some((uid, header))
        })
        .collect();
    let mut described = Vec::with_capacity(remotes.len());
    for remote in remotes {
        let Some(header) = uid_of(&remote).and_then(|uid| headers.remove(&uid)) else {
            return Progress::Failed(ProtoError::Malformed(
                "a draft the listing found was not described".to_owned(),
            ));
        };
        described.push((remote, header));
    }
    Progress::Done(Told::DraftHeaders(described))
}

/// `DRAFT HEADER Message-ID "<id>"`: the search that finds a draft's copies by the id every one
/// of them carries, and by the `\Draft` flag every one was uploaded with. A message without it
/// is not a copy of the draft, whatever its id: the sent message itself, filed in Drafts by a
/// server or client that keeps no Sent folder, carries the same `Message-ID`, and is never
/// marked for removal. `None` for an id that is not one this client gives a draft, which is ASCII
/// with one `@` and nothing that could close the quoted string or the brackets.
fn draft_search(message_id: &str) -> Option<String> {
    let fits = !message_id.is_empty()
        && message_id.matches('@').count() == 1
        && message_id
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\' | b'<' | b'>'));
    fits.then(|| format!("DRAFT HEADER Message-ID \"<{message_id}>\""))
}

/// The registered keyword for a message that has been forwarded (RFC 9051 §2.3.2).
const FORWARDED: &str = "$Forwarded";

/// The wire spelling of a keyword. `$`-prefixed keywords are the registered ones (RFC 5788).
fn keyword_atom(keyword: mail_domain::Keyword) -> &'static str {
    match keyword {
        mail_domain::Keyword::MdnSent => "$MDNSent",
        mail_domain::Keyword::Answered => "\\Answered",
        mail_domain::Keyword::Forwarded => FORWARDED,
        mail_domain::Keyword::Phishing => "$Phishing",
    }
}

/// One message as an envelope walk saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Surveyed {
    remote: RemoteRef,
    size: u64,
    read: mail_domain::ReadState,
    star: mail_domain::Star,
    /// Whether `FLAGS` has `\Answered`.
    answered: bool,
    /// Gmail's user labels, empty everywhere else. See [`user_labels`].
    labels: Vec<String>,
    /// Gmail's conversation id for it (`X-GM-THRID`), absent everywhere else.
    thread: Option<String>,
    /// Every keyword in `FLAGS`: the flags that are not system flags.
    keywords: Vec<String>,
    /// The flag colour the keywords spell ([`mail_domain::Hue::from_keywords`]).
    hue: mail_domain::Hue,
}

/// The UIDVALIDITY a batch of references carries, so re-parsed rows key to the same rows.
///
/// Every reference in one batch comes from one mailbox — a fetch is issued after a `SELECT` —
/// so taking it from the first is exact rather than an approximation.
fn uidvalidity_of(remotes: &[RemoteRef]) -> u32 {
    remotes
        .iter()
        .find_map(|r| match r {
            RemoteRef::Imap { uidvalidity, .. } => Some(*uidvalidity),
            _ => None,
        })
        .unwrap_or(0)
}

/// The user labels in an `X-GM-LABELS (…)` list.
///
/// Gmail mixes two things in that list: labels the user made, and its own names for mailboxes
/// and flags — `\Inbox`, `\Sent`, `\Draft`, `\Trash`, `\Spam`, `\Important`, `\Starred`,
/// `\Muted`. The second kind is already `mailbox` and `read` and `star` here, so carrying them
/// through as labels would put `\Inbox` on every message in the inbox and `\Starred` on
/// everything starred — noise on every row, and a "label" the user cannot remove.
///
/// Anything beginning with a backslash is dropped rather than a fixed list being matched: Gmail
/// has added to that set before, and a client that enumerates it inherits the next name as a
/// label. Real labels cannot start with one — Gmail rejects the character.
///
/// Values are atoms or quoted strings, and a quoted one may contain an escaped quote or
/// backslash. `&` is Gmail's modified UTF-7 for non-ASCII names, which [`crate::mutf7`] decodes:
/// a Chinese label arrives as `&Ux1Tgg-` on the wire and must not be shown that way.
fn user_labels(line: &str) -> Vec<String> {
    let Some(rest) = after_atom_list(line, "X-GM-LABELS ") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut chars = rest.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_whitespace() {
            continue;
        }
        let mut value = String::new();
        if c == '"' {
            while let Some(c) = chars.next() {
                match c {
                    '\\' => value.push(chars.next().unwrap_or('\\')),
                    '"' => break,
                    other => value.push(other),
                }
            }
        } else {
            value.push(c);
            while let Some(&next) = chars.peek() {
                if next.is_whitespace() {
                    break;
                }
                value.push(next);
                chars.next();
            }
        }
        // Not a label: a flag colour's bits, which Gmail lists beside the labels it keeps.
        let colour_bit = mail_domain::FLAG_BIT_KEYWORDS
            .iter()
            .any(|bit| bit.eq_ignore_ascii_case(&value));
        // Nor is the mark of a forwarded message, listed there as the bits are.
        let forwarded = value.eq_ignore_ascii_case(FORWARDED);
        if value.is_empty() || value.starts_with('\\') || colour_bit || forwarded {
            continue;
        }
        out.push(crate::mutf7::decode(&value));
    }
    out
}

/// The contents of the parenthesised list following `key`, if there is one.
///
/// Nesting is not a possibility here — a label list is flat — so counting depth would be
/// answering a question the grammar does not ask.
fn after_atom_list<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let at = line.find(key)? + key.len();
    let rest = line.get(at..)?.strip_prefix('(')?;
    let end = rest.find(')')?;
    rest.get(..end)
}

/// Pull `UID`, `RFC822.SIZE` and `FLAGS` out of untagged `FETCH` responses.
///
/// Text scanning rather than a typed tree, matching what the rest of this backend does with
/// untagged responses and for the reason given on [`crate::Untagged`]: the caller needs shapes
/// this crate has no opinion about, and a lossy translation in the middle is worse than
/// re-reading at the edge.
///
/// A response with no `UID` is skipped rather than guessed at. Sequence numbers shift when
/// anything is expunged, so a message addressed by one is a message addressed wrongly.
fn parse_fetches(untagged: &[crate::Untagged], mailbox: &str, uidvalidity: u32) -> Vec<Surveyed> {
    let mut out = Vec::new();
    for line in untagged.iter().filter(|u| u.text.contains("FETCH")) {
        let text = protocol_text(line);
        // a line with no UID is not a fetch answer
        let Some(uid) = after_atom(&text, "UID ").and_then(|v| v.parse::<u32>().ok()) else {
            continue;
        };
        // Absent size is 0, which sorts into the first band. Fetching a small message early is
        // the cheap mistake; treating an unknown size as enormous would defer it for ever.
        let size = after_atom(&text, "RFC822.SIZE ")
            // a size that is no number is unknown
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let flags = flag_list(&text);
        out.push(Surveyed {
            answered: flags.iter().any(|f| f.eq_ignore_ascii_case("\\Answered")),
            labels: user_labels(&text),
            thread: after_atom(&text, "X-GM-THRID ")
                .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())),
            hue: mail_domain::Hue::from_keywords(&flags),
            keywords: flags
                .iter()
                .filter(|f| !f.starts_with('\\'))
                .cloned()
                .collect(),
            remote: RemoteRef::Imap {
                mailbox: mailbox.to_owned(),
                // The mailbox's own UIDVALIDITY, not zero. `remote_map` keys on it, so a
                // reference carrying the wrong one is a row that matches no real message — and
                // a reference carrying zero is every mailbox's row at once.
                uidvalidity,
                uid,
            },
            size,
            read: if flags.iter().any(|f| f.eq_ignore_ascii_case("\\Seen")) {
                mail_domain::ReadState::Read
            } else {
                mail_domain::ReadState::Unread
            },
            star: if flags.iter().any(|f| f.eq_ignore_ascii_case("\\Flagged")) {
                mail_domain::Star::Starred
            } else {
                mail_domain::Star::Unstarred
            },
        });
    }
    out
}

/// The UIDs in an untagged `SEARCH` response.
///
/// `* SEARCH 101 102 103`, and `* SEARCH` alone for an empty mailbox — which is a real answer
/// meaning "everything you hold is gone", not a parse failure, and must come back as an empty
/// list rather than nothing at all.
fn parse_search(untagged: &[crate::Untagged], mailbox: &str, uidvalidity: u32) -> Vec<RemoteRef> {
    untagged
        .iter()
        .filter_map(|u| {
            let rest = u.text.trim().strip_prefix("* SEARCH")?;
            Some(
                rest.split_whitespace()
                    // a number that does not parse is not a UID
                    .filter_map(|n| n.parse::<u32>().ok()),
            )
        })
        .flatten()
        .map(|uid| RemoteRef::Imap {
            mailbox: mailbox.to_owned(),
            uidvalidity,
            uid,
        })
        .collect()
}

/// Every untagged `FETCH`, parsed properly, as `(uid, attributes)`.
///
/// The text-scanning helpers below are enough for flags and sizes. They are not enough for a
/// `BODYSTRUCTURE`, which nests, quotes and carries literals, or for several `BODY[...]`
/// literals in one response, so these go through `imap-proto` from the response's own bytes.
/// A response it cannot parse is skipped: the message it described is fetched whole instead.
fn typed_fetches(
    untagged: &[crate::Untagged],
) -> Vec<(u32, Vec<imap_proto::AttributeValue<'static>>)> {
    untagged
        .iter()
        .filter_map(|u| match imap_proto::Response::parse(&u.raw) {
            Ok((_, imap_proto::Response::Fetch(_, attrs))) => {
                let uid = attrs.iter().find_map(|a| match a {
                    imap_proto::AttributeValue::Uid(uid) => Some(*uid),
                    _ => None,
                })?;
                Some((uid, attrs.into_iter().map(|a| a.into_owned()).collect()))
            }
            _ => None,
        })
        .collect()
}

fn uid_of(remote: &RemoteRef) -> Option<u32> {
    match remote {
        RemoteRef::Imap { uid, .. } => Some(*uid),
        RemoteRef::Pop { .. } | RemoteRef::Graph { .. } | RemoteRef::Jmap { .. } => None,
    }
}

/// A `BODYSTRUCTURE` as a [`PartTree`], or `None` if it cannot be rebuilt from its parts.
///
/// `path` is the section of `body` as numbers. The root of a multipart has the empty section;
/// a root that is not multipart is section `1` (RFC 3501 §6.4.5).
fn part_tree(body: &imap_proto::BodyStructure<'_>, path: &[u32]) -> Option<PartTree> {
    use imap_proto::BodyStructure as B;
    let section =
        |path: &[u32]| mail_domain::Section::of(if path.is_empty() { &[1u32][..] } else { path });
    match body {
        B::Multipart { common, bodies, .. } => {
            // Without its boundary a multipart cannot be written back out, and one that is
            // unusable makes the whole tree so.
            let boundary = common
                .ty
                .params
                .iter()
                .flatten()
                .find(|(k, _)| k.eq_ignore_ascii_case("boundary"))
                .map(|(_, v)| v.to_string())?;
            let parts = bodies
                .iter()
                .enumerate()
                .map(|(i, child)| {
                    let mut child_path = path.to_vec();
                    child_path.push(i as u32 + 1);
                    part_tree(child, &child_path)
                })
                .collect::<Option<Vec<_>>>()?;
            Some(PartTree::Multipart {
                section: if path.is_empty() {
                    mail_domain::Section::root()
                } else {
                    section(path)?
                },
                subtype: common.ty.subtype.to_ascii_lowercase(),
                boundary,
                parts,
            })
        }
        B::Basic { common, other, .. }
        | B::Text { common, other, .. }
        | B::Message { common, other, .. } => Some(PartTree::Leaf {
            section: section(path)?,
            mime: mail_domain::media_type::parse(&format!(
                "{}/{}",
                common.ty.ty, common.ty.subtype
            )),
            octets: u64::from(other.octets),
            attachment: common
                .disposition
                .as_ref()
                .is_some_and(|d| d.ty.eq_ignore_ascii_case("attachment")),
        }),
    }
}

/// Whether `s` is a section this client asks for: `HEADER`, or dotted part numbers with an
/// optional `.MIME`. Nothing else may reach the command line.
fn is_section(s: &str) -> bool {
    if s == "HEADER" {
        return true;
    }
    let numbers = s.strip_suffix(".MIME").unwrap_or(s);
    !numbers.is_empty()
        && numbers.split('.').all(|n| {
            !n.is_empty() && n.len() <= 9 && n.bytes().all(|b| b.is_ascii_digit()) && n != "0"
        })
}

/// The name a section was asked for by, from the name the server answered with.
fn section_name(path: &imap_proto::SectionPath) -> String {
    use imap_proto::{MessageSection as M, SectionPath as P};
    let word = |m: &M| match m {
        M::Header => "HEADER",
        M::Mime => "MIME",
        M::Text => "TEXT",
    };
    match path {
        P::Full(m) => word(m).to_owned(),
        P::Part(numbers, rest) => {
            let mut name = numbers
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(".");
            if let Some(m) = rest {
                name.push('.');
                name.push_str(word(m));
            }
            name
        }
    }
}

/// UID ranges from every `VANISHED` response, `(EARLIER)` or not, as `(first, last)`.
///
/// A range the server wrote backwards, `9:3`, is the same range (RFC 3501 §9 `seq-range`). A
/// malformed response never gets here — `imap-proto` rejects it and the session fails — but an
/// element that does not parse is skipped rather than guessed at all the same: this list can
/// only ever remove held mail, and the error to make is the one that removes less.
fn parse_vanished(untagged: &[crate::Untagged]) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for line in untagged {
        let Some(rest) = line.text.trim().strip_prefix("* VANISHED") else {
            continue;
        };
        let rest = rest.trim_start();
        let set = rest.strip_prefix("(EARLIER)").unwrap_or(rest).trim();
        for element in set.split(',') {
            let (lo, hi) = element.split_once(':').unwrap_or((element, element));
            if let (Ok(lo), Ok(hi)) = (lo.trim().parse::<u32>(), hi.trim().parse::<u32>()) {
                out.push((lo.min(hi), lo.max(hi)));
            }
        }
    }
    out
}

/// The value following `key`, up to the next space or closing paren.
/// A response's text with its literal cut out: the protocol, without the mail.
///
/// A header or body can say `UID 7` or `FLAGS (\Seen)` as easily as the response around it,
/// and a server may put `UID` after the literal as well as before it. Scanning the whole text
/// finds whichever comes first.
fn protocol_text(u: &crate::Untagged) -> std::borrow::Cow<'_, str> {
    let Some(literal) = u.literal() else {
        return std::borrow::Cow::Borrowed(&u.text);
    };
    // `literal` borrows from `raw`, so its offset there is the distance between the two.
    let start = literal.as_ptr() as usize - u.raw.as_ptr() as usize;
    let mut outside = u.raw[..start].to_vec();
    outside.extend_from_slice(&u.raw[start + literal.len()..]);
    std::borrow::Cow::Owned(String::from_utf8_lossy(&outside).into_owned())
}

fn after_atom(text: &str, key: &str) -> Option<String> {
    let at = text.find(key)? + key.len();
    let rest = &text[at..];
    let end = rest.find([' ', ')', '\r', '\n']).unwrap_or(rest.len());
    Some(rest[..end].to_owned())
}

/// The atoms inside `FLAGS (...)`.
fn flag_list(text: &str) -> Vec<String> {
    let Some(at) = text.find("FLAGS (") else {
        return Vec::new();
    };
    let rest = &text[at + "FLAGS (".len()..];
    let Some(end) = rest.find(')') else {
        return Vec::new();
    };
    rest[..end].split_whitespace().map(str::to_owned).collect()
}

/// `UIDVALIDITY`, `UIDNEXT` and `HIGHESTMODSEQ` from the responses to `SELECT`/`EXAMINE`.
///
/// Zero and `None` when absent. A server that does not say is a server we cannot resume
/// against, and the next pass surveys from the beginning — correct and slow, rather than wrong
/// and fast.
///
/// `HIGHESTMODSEQ` is `None` rather than zero when missing, because zero is a value a server
/// could legitimately report and "did not say" is not a modseq.
fn mailbox_state(untagged: &[crate::Untagged]) -> (u32, u32, Option<u64>) {
    let number = |name: &str| {
        crate::imap::response_code(untagged, name)
            // Out of range is taken as unreported, as a missing code is.
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0)
    };
    (
        number("UIDVALIDITY"),
        number("UIDNEXT"),
        crate::imap::response_code(untagged, "HIGHESTMODSEQ"),
    )
}

/// A UID set from remote references, or `None` when none of them are IMAP.
fn uid_set(remotes: &[RemoteRef]) -> Option<String> {
    let uids: Vec<String> = remotes
        .iter()
        .filter_map(|r| match r {
            RemoteRef::Imap { uid, .. } => Some(uid.to_string()),
            RemoteRef::Pop { .. } | RemoteRef::Graph { .. } | RemoteRef::Jmap { .. } => None,
        })
        .collect();
    (!uids.is_empty()).then(|| uids.join(","))
}

/// The mailbox these references live in.
///
/// One message may be in several, and a `UID STORE` addresses one selected mailbox, so the
/// caller splits by mailbox first, and this takes the first as the group's mailbox.
fn mailbox_of(remotes: &[RemoteRef], account: AccountId) -> MailboxRef {
    let path = remotes
        .iter()
        .find_map(|r| match r {
            RemoteRef::Imap { mailbox, .. } => Some(mailbox.clone()),
            RemoteRef::Pop { .. } | RemoteRef::Graph { .. } | RemoteRef::Jmap { .. } => None,
        })
        .unwrap_or_else(|| "INBOX".to_owned());
    MailboxRef { account, path }
}

/// Gmail's system label for a role, or `None` for the archive.
///
/// All Mail is not a label: a message is in it by being in the account, and archiving is
/// `\Inbox` taken away and nothing added. `\All` is a LIST attribute, never one of Gmail's
/// labels, and a `+X-GM-LABELS (\All)` made a user label of that name on the account.
fn gmail_label(role: MailboxRole) -> Option<&'static str> {
    Some(match role {
        MailboxRole::Inbox => "\\Inbox",
        // `\Sent` is Gmail's to give, and a STORE of it is refused or does nothing.
        MailboxRole::Archive | MailboxRole::Sent => return None,
        MailboxRole::Drafts => "\\Draft",
        MailboxRole::Trash => "\\Trash",
        MailboxRole::Spam => "\\Spam",
    })
}

fn quoted_labels(labels: &[String]) -> String {
    labels
        .iter()
        .map(|l| {
            if l.starts_with('\\') {
                l.clone()
            } else {
                format!("\"{}\"", l.replace('\\', "\\\\").replace('"', "\\\""))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A role from one `LIST` line, using its SPECIAL-USE attributes only.
///
/// Never the name: Gmail localises them, so a German account has
/// `[Google Mail]/Alle Nachrichten` and matching on "All Mail" finds nothing.
/// A system flag as IMAP spells it.
fn wire_flag(flag: SystemFlag) -> &'static str {
    match flag {
        SystemFlag::Seen => "\\Seen",
        SystemFlag::Answered => "\\Answered",
        SystemFlag::Flagged => "\\Flagged",
        SystemFlag::Draft => "\\Draft",
    }
}

/// `[APPENDUID <uidvalidity> <uid>]` in a tagged `OK` (RFC 4315 §3), as numbers.
///
/// Read from the response code, never assumed from `UIDPLUS` being advertised: servers exist
/// that advertise it and omit the code. A uid *set* — which only a multi-message append
/// returns — is not one message's address and yields nothing.
fn appenduid(text: &str) -> Option<(u32, u32)> {
    let upper = text.to_ascii_uppercase();
    let at = upper.find("[APPENDUID ")?;
    let rest = &text[at + "[APPENDUID ".len()..];
    let inner = &rest[..rest.find(']')?];
    let mut words = inner.split_whitespace();
    // a response code that does not parse is none
    let uidvalidity = words.next()?.parse().ok()?;
    // a response code that does not parse is none
    let uid = words.next()?.parse().ok()?;
    Some((uidvalidity, uid))
}

/// `[COPYUID <uidvalidity> <source set> <destination set>]` (RFC 4315 §3), as the destination's
/// `UIDVALIDITY` and each source UID paired with its destination UID.
///
/// The two sets are paired in order, which is what the RFC promises. Sets whose sizes differ, or
/// which do not parse, yield nothing: an address guessed wrong is worse than none, because an
/// operation sent to it lands on another message.
fn copyuid(text: &str) -> Option<(u32, Vec<(u32, u32)>)> {
    let upper = text.to_ascii_uppercase();
    let at = upper.find("[COPYUID ")?;
    let rest = &text[at + "[COPYUID ".len()..];
    let inner = &rest[..rest.find(']')?];
    let mut words = inner.split_whitespace();
    // a response code that does not parse is none
    let uidvalidity = words.next()?.parse().ok()?;
    let from = uid_list(words.next()?)?;
    let to = uid_list(words.next()?)?;
    (from.len() == to.len()).then(|| (uidvalidity, from.into_iter().zip(to).collect()))
}

/// Most UIDs one `COPYUID` set is expanded to. A move names the UIDs it moved, and a range far
/// wider than any batch this client sends is not an answer to one of them.
const MOST_COPIED: u64 = 100_000;

/// A UID set — `4,7:9` — as the UIDs it names, in the order written; a range `a:b` runs from `a`
/// to `b` whichever is larger.
fn uid_list(set: &str) -> Option<Vec<u32>> {
    let mut out = Vec::new();
    for part in set.split(',') {
        let (a, b) = match part.split_once(':') {
            // a set that does not parse is none
            Some((a, b)) => (a.parse::<u32>().ok()?, b.parse::<u32>().ok()?),
            None => {
                // a set that does not parse is none
                let one = part.parse::<u32>().ok()?;
                (one, one)
            }
        };
        let span = u64::from(a.abs_diff(b)) + 1;
        if out.len() as u64 + span > MOST_COPIED {
            return None;
        }
        if a <= b {
            out.extend(a..=b);
        } else {
            out.extend((b..=a).rev());
        }
    }
    Some(out)
}

/// The folder `op` moves its messages into, on a server whose folders are folders
/// ([`ArchiveMeans::MoveToFolder`]); `None` for anything else, and for a role the server named
/// no folder for, which is refused rather than moved.
///
/// Public so the runtime can tell which folder's sync should find a message the server moved
/// without saying where (no `COPYUID`), from the same answer the move itself was sent with.
pub fn move_target(caps: &AccountCaps, op: &mail_domain::ProtoOp) -> Option<String> {
    let ArchiveMeans::MoveToFolder(archive) = &caps.archive else {
        return None;
    };
    match op {
        mail_domain::ProtoOp::SetMailbox { role, .. } => role_folder(caps, archive, *role),
        mail_domain::ProtoOp::File { folder, .. } => Some(folder.clone()),
        _ => None,
    }
}

/// The folder serving `role` on a server whose archive is the folder `archive`.
///
/// Per role: the archive folder whatever the role would file a trashed message in Archive and
/// move a restored one from Archive to Archive.
fn role_folder(caps: &AccountCaps, archive: &str, role: MailboxRole) -> Option<String> {
    match role {
        MailboxRole::Archive => Some(archive.to_owned()),
        MailboxRole::Inbox => Some(
            caps.folders
                .path(MailboxRole::Inbox)
                .unwrap_or("INBOX")
                .to_owned(),
        ),
        other => caps.folders.path(other).map(str::to_owned),
    }
}

/// What a move into or out of Junk says to the server's filter, and to other clients'
/// (RFC 9051 §2.3.2, Apple Mail and Thunderbird read the same two): `$Junk` going in, `$NotJunk`
/// coming out of the Junk folder to the inbox, and the other one taken off. Any other move, an
/// archive or a trash out of Junk among them, says nothing: that is no word on whether it was
/// junk.
///
/// Each is a STORE that only informs: one the server refuses (Exchange answers `BAD` to a
/// keyword it does not keep) is passed over, and the move goes on.
fn junk_marks(caps: &AccountCaps, source: &str, role: MailboxRole, set: &str) -> Vec<ImapCommand> {
    let from_junk = caps
        .folders
        .path(MailboxRole::Spam)
        .is_some_and(|junk| same_folder(junk, source));
    let (on, off) = match role {
        MailboxRole::Spam => ("$Junk", "$NotJunk"),
        MailboxRole::Inbox if from_junk => ("$NotJunk", "$Junk"),
        _ => return Vec::new(),
    };
    vec![
        ImapCommand::UidStore {
            set: set.to_owned(),
            what: format!("+FLAGS ({on})"),
            tolerate: true,
        },
        ImapCommand::UidStore {
            set: set.to_owned(),
            what: format!("-FLAGS ({off})"),
            tolerate: true,
        },
    ]
}

/// Whether two paths name one mailbox: exactly, or `INBOX` in any case (RFC 9051 §5.1).
fn same_folder(a: &str, b: &str) -> bool {
    a == b || (a.eq_ignore_ascii_case("INBOX") && b.eq_ignore_ascii_case("INBOX"))
}

/// Where each of `remotes` landed in `target`, by the server's `COPYUID` if it gave one.
fn landed_at(
    remotes: Vec<RemoteRef>,
    target: &str,
    copied: Option<(u32, Vec<(u32, u32)>)>,
) -> Vec<Moved> {
    // no COPYUID response means no pairs
    let (uidvalidity, pairs) = copied.unwrap_or_default();
    remotes
        .into_iter()
        .map(|from| {
            let to = uid_of(&from)
                .and_then(|uid| pairs.iter().find(|(source, _)| *source == uid))
                .map(|(_, uid)| RemoteRef::Imap {
                    mailbox: target.to_owned(),
                    uidvalidity,
                    uid: *uid,
                });
            Moved { from, to }
        })
        .collect()
}

impl std::fmt::Debug for ImapBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImapBackend")
            .field("account", &self.account)
            .field("job", &self.job)
            .field("session", &self.session.is_some())
            .finish()
    }
}

#[cfg(test)]
mod label_tests {
    use super::user_labels;

    /// Gmail lists a flag colour's bits beside a message's labels; they are not labels.
    #[test]
    fn a_flag_colours_bits_are_not_labels() {
        let line = "* 1 FETCH (X-GM-LABELS (\\Inbox Work $MailFlagBit0 \"$mailflagbit2\" Home))";
        assert_eq!(user_labels(line), ["Work", "Home"]);
    }
}
