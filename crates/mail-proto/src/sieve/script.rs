//! Rules and a vacation reply, written as one Sieve script (RFC 5228).
//!
//! Only what Sieve can say the same way is written. A server runs the script on delivery, with
//! the message and nothing else in front of it, so a clause about this client's own state — a
//! label, a star, a snooze — has nothing to test, and full-text search has no Sieve form that
//! matches words the way the index does. A rule using one stays with this client, which runs
//! every rule at arrival anyway; [`Compiled::local_only`] names each one and why.
//!
//! Where both run a rule, the second run finds the work done: a message filed on delivery never
//! arrives in the inbox, and one already marked read is not marked again.

use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{
    AccountCaps, AfterMatch, ArchiveMeans, Filter, MailboxRole, Rule, RuleAction, SenderPattern,
    TextMatch, Vacation,
};
use std::collections::BTreeSet;
use std::fmt;

/// Where this server keeps the roles a rule can file into, by path.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Places {
    pub archive: Option<String>,
    pub trash: Option<String>,
    pub spam: Option<String>,
}

impl Places {
    /// The folders an account's capabilities name. A role the server never named has none,
    /// and a rule filing into it stays local rather than filing into a guess.
    pub fn from_caps(caps: &AccountCaps) -> Places {
        let archive = match &caps.archive {
            // One the first message archived has yet to make is no folder to file into.
            ArchiveMeans::MoveToFolder(path) => {
                let listed = caps.folders.0.iter().any(|(held, _)| held == path);
                listed.then(|| path.clone())
            }
            ArchiveMeans::DropInbox | ArchiveMeans::LocalOnly => {
                caps.folders.path(MailboxRole::Archive).map(str::to_owned)
            }
        };
        Places {
            archive,
            trash: caps.folders.path(MailboxRole::Trash).map(str::to_owned),
            spam: caps.folders.path(MailboxRole::Spam).map(str::to_owned),
        }
    }

    fn of(&self, role: MailboxRole) -> Option<&str> {
        match role {
            MailboxRole::Archive => self.archive.as_deref(),
            MailboxRole::Trash => self.trash.as_deref(),
            MailboxRole::Spam => self.spam.as_deref(),
            MailboxRole::Inbox | MailboxRole::Sent | MailboxRole::Drafts => None,
        }
    }
}

/// Why a rule was left to this client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unmappable {
    /// A clause Sieve has no test for, named as the search language names it.
    Clause(&'static str),
    /// Labels exist in this client, not in a server's folders.
    Label,
    /// The server named no folder for this role.
    NoFolder(MailboxRole),
    /// The server's Sieve lacks this extension.
    Missing(&'static str),
    /// It sends mail or raises a notification ([`RuleAction::speaks`]). Only this client does
    /// those, and it sees only mail left in the inbox, so the whole rule stays here: a server
    /// that filed the message first would leave the client nothing to forward.
    Speaks,
}

impl fmt::Display for Unmappable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unmappable::Clause(what) => write!(f, "{what} has no Sieve test"),
            Unmappable::Label => f.write_str("a label exists only in this client"),
            Unmappable::NoFolder(role) => write!(f, "the server named no {role:?} folder"),
            Unmappable::Missing(ext) => write!(f, "the server's Sieve has no \"{ext}\""),
            Unmappable::Speaks => {
                f.write_str("it sends mail or notifies, which only this client does")
            }
        }
    }
}

/// What became of the vacation reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VacationPlaced {
    /// None was asked for.
    Absent,
    /// In the script, with its dates tested by the server (`currentdate`, RFC 5260).
    Dated,
    /// In the script without its dates, because the server cannot test them. It stays until a
    /// push after its end takes it out again.
    Undated,
    /// Left out: it has yet to begin, and the server cannot test dates. A push once it has
    /// begun puts it in.
    Outside,
    /// Left out: it has ended, and the server cannot test dates.
    Ended,
    /// Left out: the server's Sieve has no `vacation`.
    Unsupported,
}

/// A script, and what it could not say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compiled {
    pub script: String,
    /// Rules written into the script.
    pub mapped: Vec<String>,
    /// Enabled rules left to this client, by name, with why.
    pub local_only: Vec<(String, Unmappable)>,
    pub vacation: VacationPlaced,
}

impl Compiled {
    /// Whether the script does nothing at all: no rule and no reply in it.
    pub fn is_empty(&self) -> bool {
        self.mapped.is_empty()
            && !matches!(
                self.vacation,
                VacationPlaced::Dated | VacationPlaced::Undated
            )
    }
}

/// What [`Compiled::mapped`] and [`Compiled::local_only`] call the blocked senders' test.
pub const BLOCKED: &str = "Blocked Senders";

/// Write the `blocked` senders, `rules` and `vacation` as one script for a server offering `extensions` (its `SIEVE`
/// capability, as tokens).
///
/// A blocked sender's mail is filed in Spam and stopped before any rule: an address by its whole
/// From address, a domain by the From address's domain part exactly.
///
/// Rules run in their order, disabled ones are left out, and the vacation reply comes last, so
/// a rule that stops also keeps the reply from going to what it stopped. `now` decides whether a
/// dated reply goes in when the server cannot test dates itself. `client` is what the script's
/// opening comment says wrote it.
///
/// Line endings are CRLF throughout, strings included, as RFC 5228's grammar has them.
pub fn compile(
    rules: &[Rule],
    blocked: &[SenderPattern],
    vacation: Option<&Vacation>,
    extensions: &[String],
    places: &Places,
    client: &str,
    now: Timestamp,
) -> Compiled {
    let has = |name: &str| extensions.iter().any(|e| e.eq_ignore_ascii_case(name));
    let ordered = mail_domain::rule::ordered(rules);

    let mut require: BTreeSet<&'static str> = BTreeSet::new();
    let mut body = String::new();
    let mut mapped = Vec::new();
    let mut local_only = Vec::new();
    if !blocked.is_empty() {
        match blocked_block(blocked, places, &has) {
            Ok(text) => {
                require.insert("fileinto");
                body.push_str(&text);
                mapped.push(BLOCKED.to_owned());
            }
            Err(why) => local_only.push((BLOCKED.to_owned(), why)),
        }
    }
    for rule in ordered {
        match block(rule, places, &has) {
            Ok((text, needs)) => {
                require.extend(needs);
                body.push_str(&text);
                mapped.push(rule.name.clone());
            }
            Err(why) => local_only.push((rule.name.clone(), why)),
        }
    }

    let placed = match vacation {
        None => VacationPlaced::Absent,
        Some(_) if !has("vacation") => VacationPlaced::Unsupported,
        Some(v) => {
            let dated = has("date") && has("relational");
            let bounded = v.during.from.is_some() || v.during.to.is_some();
            if bounded && !dated && !v.active_at(now) {
                if v.during.to.is_some_and(|to| to <= now) {
                    VacationPlaced::Ended
                } else {
                    VacationPlaced::Outside
                }
            } else {
                require.insert("vacation");
                if bounded && dated {
                    require.insert("date");
                    require.insert("relational");
                }
                body.push_str(&vacation_block(v, bounded && dated));
                if bounded && dated {
                    VacationPlaced::Dated
                } else {
                    VacationPlaced::Undated
                }
            }
        }
    };

    let mut script = format!(
        "# Written by {client}, and replaced whenever its rules change: edit them there.\r\n"
    );
    if !require.is_empty() {
        let names: Vec<String> = require.iter().map(|n| quoted(n)).collect();
        script.push_str(&format!("require [{}];\r\n", names.join(", ")));
    }
    script.push_str(&body);
    Compiled {
        script,
        mapped,
        local_only,
        vacation: placed,
    }
}

/// The blocked senders as one `if` block, ahead of the rules.
fn blocked_block(
    blocked: &[SenderPattern],
    places: &Places,
    has: &dyn Fn(&str) -> bool,
) -> Result<String, Unmappable> {
    let spam = place(places, MailboxRole::Spam)?;
    if !has("fileinto") {
        return Err(Unmappable::Missing("fileinto"));
    }
    let mut addresses = Vec::new();
    let mut domains = Vec::new();
    for sender in blocked {
        match sender {
            SenderPattern::Address(address) => addresses.push(quoted(address)),
            SenderPattern::Domain(domain) => domains.push(quoted(domain)),
        }
    }
    let tests: Vec<String> = [(":all", addresses), (":domain", domains)]
        .into_iter()
        .filter(|(_, values)| !values.is_empty())
        .map(|(part, values)| format!("address {part} :is \"from\" [{}]", values.join(", ")))
        .collect();
    let condition = match tests.as_slice() {
        [one] => one.clone(),
        _ => format!("anyof ({})", tests.join(", ")),
    };
    Ok(format!(
        "\r\n# {BLOCKED}\r\nif {condition} {{\r\n    fileinto {};\r\n    stop;\r\n}}\r\n",
        quoted(&spam)
    ))
}

/// One rule as an `if` block, with the extensions it needs.
fn block(
    rule: &Rule,
    places: &Places,
    has: &dyn Fn(&str) -> bool,
) -> Result<(String, Vec<&'static str>), Unmappable> {
    let condition = test(&rule.filter, rule.account.clone())?;
    let mut needs = Vec::new();
    // `addflag` and `removeflag`, in the order the actions ask, so the last one wins as it does
    // when this client runs the rule.
    let mut flags: Vec<(&str, &str)> = Vec::new();
    // Sieve files a message once per `fileinto`, so several would leave copies in several
    // folders. The last one wins, as it does when this client runs the rule.
    let mut destination: Option<String> = None;
    for action in &rule.actions {
        match action {
            RuleAction::Label(_) => return Err(Unmappable::Label),
            RuleAction::MarkRead => flags.push(("addflag", "\\Seen")),
            RuleAction::MarkUnread => flags.push(("removeflag", "\\Seen")),
            RuleAction::Star => flags.push(("addflag", "\\Flagged")),
            RuleAction::Notify | RuleAction::Forward(_) | RuleAction::Reply(_) => {
                return Err(Unmappable::Speaks);
            }
            RuleAction::Archive => destination = Some(place(places, MailboxRole::Archive)?),
            RuleAction::Trash => destination = Some(place(places, MailboxRole::Trash)?),
            RuleAction::Spam => destination = Some(place(places, MailboxRole::Spam)?),
            RuleAction::File(path) => destination = Some(path.clone()),
        }
    }
    if !flags.is_empty() {
        if !has("imap4flags") {
            return Err(Unmappable::Missing("imap4flags"));
        }
        needs.push("imap4flags");
    }
    if destination.is_some() {
        if !has("fileinto") {
            return Err(Unmappable::Missing("fileinto"));
        }
        needs.push("fileinto");
    }

    let mut out = format!("\r\n# {}\r\nif {condition} {{\r\n", comment(&rule.name));
    // Flags first: `fileinto` stores the message with the flags set so far (RFC 5232 §3).
    for (command, flag) in flags {
        out.push_str(&format!("    {command} {};\r\n", quoted(flag)));
    }
    if let Some(path) = destination {
        out.push_str(&format!("    fileinto {};\r\n", quoted(&path)));
    }
    if rule.after == AfterMatch::Stop {
        out.push_str("    stop;\r\n");
    }
    out.push_str("}\r\n");
    Ok((out, needs))
}

fn place(places: &Places, role: MailboxRole) -> Result<String, Unmappable> {
    places
        .of(role)
        .map(str::to_owned)
        .ok_or(Unmappable::NoFolder(role))
}

/// A filter as a Sieve test, or the clause that has none.
///
/// Text comparisons use Sieve's default comparator, `i;ascii-casemap`: ASCII case folded and
/// nothing else, which is what `From`, `To` and `Subject` promise here too. Header tests
/// decode RFC 2047 words before comparing (RFC 5228 §2.7.2), as this client's parser does.
fn test(filter: &Filter, account: AccountId) -> Result<String, Unmappable> {
    Ok(match filter {
        Filter::All => "true".to_owned(),
        Filter::Nothing => "false".to_owned(),
        Filter::And(fs) => joined("allof", "true", fs, account)?,
        Filter::Or(fs) => joined("anyof", "false", fs, account)?,
        Filter::Not(f) => format!("not {}", test(f, account)?),
        // The script is the account's own, so the clause is settled before it is written.
        Filter::Account(id) => if *id == account { "true" } else { "false" }.to_owned(),
        Filter::From(m) => address_test(&["from"], m, "from:")?,
        Filter::FromAddress(email) => {
            address_test(&["from"], &TextMatch::Exact(email.to_string()), "from:")?
        }
        // The VIP list is this client's, and a script on the server cannot read it.
        Filter::Vip => return Err(Unmappable::Clause("is:vip")),
        Filter::To(m) => address_test(&["to", "cc"], m, "to:")?,
        Filter::Cc(m) => address_test(&["cc"], m, "cc:")?,
        Filter::Subject(TextMatch::Contains(s)) => {
            format!("header :contains \"subject\" {}", quoted(s))
        }
        Filter::Subject(TextMatch::Exact(s)) => format!("header :is \"subject\" {}", quoted(s)),
        Filter::Text(_) => return Err(Unmappable::Clause("full text")),
        Filter::InMailbox(_) | Filter::InFolder(_) => return Err(Unmappable::Clause("in:")),
        Filter::Read(_) => return Err(Unmappable::Clause("is:read / is:unread")),
        Filter::Starred(_) => return Err(Unmappable::Clause("is:starred")),
        Filter::HasLabel(_) => return Err(Unmappable::Clause("label:")),
        Filter::Date(_) => return Err(Unmappable::Clause("before: / after:")),
        Filter::NewerThan(_) | Filter::OlderThan(_) => {
            return Err(Unmappable::Clause("newer_than: / older_than:"));
        }
        Filter::HasAttachment => return Err(Unmappable::Clause("has:attachment")),
        // `exists` of a list asks for all of them (RFC 5228 §5.5), so each is asked alone.
        Filter::MailingList => format!(
            "anyof (exists {}, exists {})",
            quoted("List-Id"),
            quoted("List-Unsubscribe")
        ),
        Filter::FileName(_) => return Err(Unmappable::Clause("filename:")),
        Filter::Snoozed | Filter::SnoozeDue => return Err(Unmappable::Clause("is:snoozed")),
        Filter::Pinned => return Err(Unmappable::Clause("is:pinned")),
        Filter::Muted => return Err(Unmappable::Clause("is:muted")),
        // A script sees a message as it arrives, before anyone has flagged it.
        Filter::Flag(_) => return Err(Unmappable::Clause("flag:")),
        // Sieve's size is the whole message's (RFC 5228 §5.9), headers included.
        Filter::Larger(bytes) => format!("size :over {bytes}"),
        Filter::Smaller(bytes) => format!("size :under {bytes}"),
        Filter::Category(_) => return Err(Unmappable::Clause("category:")),
    })
}

/// `allof (a, b)`, with the empty case written as the fold's identity.
fn joined(
    name: &str,
    empty: &str,
    filters: &[Filter],
    account: AccountId,
) -> Result<String, Unmappable> {
    let tests = filters
        .iter()
        .map(|f| test(f, account.clone()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(match tests.as_slice() {
        [] => empty.to_owned(),
        [one] => one.clone(),
        _ => format!("{name} ({})", tests.join(", ")),
    })
}

/// An address clause. `Contains` looks in the whole header, which holds both the name and the
/// address this client matches separately; that is the same answer unless the needle spans the
/// two, so a needle with the punctuation that sits between them stays local. `Exact` is written
/// only for a whole address: an exact display name has no Sieve test.
fn address_test(
    headers: &[&str],
    m: &TextMatch,
    clause: &'static str,
) -> Result<String, Unmappable> {
    let list = if let [one] = headers {
        quoted(one)
    } else {
        let names: Vec<String> = headers.iter().map(|h| quoted(h)).collect();
        format!("[{}]", names.join(", "))
    };
    match m {
        TextMatch::Contains(s) if !s.contains(['<', '>', '"', ',']) => {
            Ok(format!("header :contains {list} {}", quoted(s)))
        }
        TextMatch::Exact(s) if s.contains('@') => {
            Ok(format!("address :all :is {list} {}", quoted(s)))
        }
        TextMatch::Contains(_) | TextMatch::Exact(_) => Err(Unmappable::Clause(clause)),
    }
}

/// The vacation reply, tested against its dates when `dated`.
fn vacation_block(v: &Vacation, dated: bool) -> String {
    let mut command = format!(
        "vacation :days {} :subject {}",
        v.days.max(1),
        quoted(&v.subject)
    );
    if let Some(from) = &v.from {
        command.push_str(&format!(" :from {}", quoted(from)));
    }
    if !v.addresses.is_empty() {
        let list: Vec<String> = v.addresses.iter().map(|a| quoted(a)).collect();
        command.push_str(&format!(" :addresses [{}]", list.join(", ")));
    }
    command.push_str(&format!(" {};", quoted(&v.body)));

    let mut out = String::from("\r\n# Vacation reply\r\n");
    let mut bounds = Vec::new();
    if dated {
        // Compared as ISO 8601 text in UTC, to the second and without a zone suffix: a string
        // with the server's suffix sorts after the same instant without one, so "at or after the
        // start" holds from the start's first second and "before the end" stops at the end's.
        if let Some(from) = v.during.from {
            bounds.push(format!(
                "currentdate :zone \"+0000\" :value \"ge\" \"iso8601\" {}",
                quoted(&from.strftime("%Y-%m-%dT%H:%M:%S").to_string())
            ));
        }
        if let Some(to) = v.during.to {
            bounds.push(format!(
                "currentdate :zone \"+0000\" :value \"lt\" \"iso8601\" {}",
                quoted(&to.strftime("%Y-%m-%dT%H:%M:%S").to_string())
            ));
        }
    }
    match bounds.as_slice() {
        [] => out.push_str(&format!("{command}\r\n")),
        [one] => out.push_str(&format!("if {one} {{\r\n    {command}\r\n}}\r\n")),
        _ => out.push_str(&format!(
            "if allof ({}) {{\r\n    {command}\r\n}}\r\n",
            bounds.join(", ")
        )),
    }
    out
}

/// `text` as a Sieve quoted string (RFC 5228 §2.4.2).
///
/// A backslash and a double quote are escaped, line breaks become CRLF (a quoted string may
/// span lines), and NUL, which no Sieve string may hold, is dropped.
pub fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\0' => {}
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str("\r\n");
            }
            '\n' => out.push_str("\r\n"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// A rule's name as a comment: on one line, so a name cannot end the comment and start a
/// command.
fn comment(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}
