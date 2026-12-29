//! `mailo rules`, `mailo sieve` and `mailo vacation`: what may be typed after them, as the commands
//! [`mail_core::rules`] runs.

use super::command::{flag, word};
use clap::builder::NonEmptyStringValueParser;
use clap::{ArgAction, ArgGroup, Args, Subcommand};
use jiff::Timestamp;
use mail_core::Mail;
use mail_core::Store;
use mail_core::error::CoreError;
use mail_core::rules::server::{
    KeptVacation, PushDone, ScriptState, ServerOff, SieveCmd, SieveDone, SieveStatus, VacationCmd,
    VacationDone,
};
use mail_core::rules::{AccountRules, RulesCmd, RulesDone, RunProgress};
use mail_domain::{AfterMatch, Rule, RuleAction, RuleState, Vacation};
use mail_logic::rules::manage::Step;
use mail_logic::rules::server::AwayServer;
use mail_os::said::rules::said;
use mail_proto::sieve::Takeover;
use std::path::PathBuf;

/// `mailo rules …`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Rules {
    #[command(subcommand)]
    pub verb: Option<RulesCommand>,
    /// Only the rules of this account
    #[arg(long, value_name = "ADDRESS")]
    pub account: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum RulesCommand {
    /// Every rule, in the order it runs
    List {
        /// Only the rules of this account
        #[arg(long, value_name = "ADDRESS")]
        account: Option<String>,
    },
    /// Run a rule on each sync, over the new inbox mail that a search matches
    #[command(override_usage = "mailo rules add [OPTIONS] <NAME> <SEARCH>...")]
    Add(RuleWords),
    /// Delete a rule
    Remove(Named),
    /// Switch a rule on
    Enable(Named),
    /// Switch a rule off
    Disable(Named),
    /// Have a rule run one place earlier or later
    Move {
        #[command(flatten)]
        rule: Named,
        #[arg(value_enum)]
        to: Way,
    },
    /// Run a rule now over the mail already here
    ///
    /// It forwards, replies and notifies only as mail arrives.
    Run {
        #[command(flatten)]
        rule: Named,
        /// Only in the folder at this path
        #[arg(long = "in", value_name = "FOLDER")]
        folder: Option<String>,
        /// How many conversations to take at a time
        #[arg(long, default_value_t = 200, value_parser = clap::value_parser!(u32).range(1..))]
        batch: u32,
    },
}

/// Which way a rule moves in the order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Way {
    Up,
    Down,
}

/// One rule, by its name.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct Named {
    #[arg(value_parser = word)]
    name: String,
    /// The account it is on, when there is more than one
    #[arg(long, value_name = "ADDRESS")]
    account: Option<String>,
}

/// A rule to add. With no condition it would file every message the account receives, and with
/// nothing to do it would do nothing: both are asked for.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
#[command(group(
    ArgGroup::new("does").required(true).multiple(true).args([
        "read", "unread", "star", "label", "folder", "archive", "spam", "trash", "notify",
        "forward", "reply", "stop",
    ])
))]
pub struct RuleWords {
    #[command(flatten)]
    rule: Named,
    /// The condition, in the words `search` takes; join conditions with OR for any of them
    #[arg(required = true, value_name = "SEARCH", value_parser = word)]
    query: Vec<String>,
    /// Mark it read
    #[arg(long)]
    read: bool,
    /// Mark it unread
    #[arg(long)]
    unread: bool,
    /// Star it
    #[arg(long)]
    star: bool,
    /// Give it this label
    #[arg(long, value_name = "NAME", value_parser = word)]
    label: Vec<String>,
    /// Move it to the folder at this path
    #[arg(long, value_name = "PATH", value_parser = word)]
    folder: Vec<String>,
    /// File it in Archive
    #[arg(long)]
    archive: bool,
    /// Move it to Spam
    #[arg(long)]
    spam: bool,
    /// Move it to Trash
    #[arg(long)]
    trash: bool,
    /// Notify of it
    #[arg(long)]
    notify: bool,
    /// Forward it to this address
    #[arg(long, value_name = "ADDRESS", value_parser = RuleAction::forward)]
    forward: Vec<RuleAction>,
    /// Answer it with this template
    #[arg(long, value_name = "TEMPLATE", value_parser = word)]
    reply: Vec<String>,
    /// Keep later rules from seeing it
    #[arg(long = "stop", action = ArgAction::SetTrue,
          value_parser = flag(AfterMatch::Continue, AfterMatch::Stop))]
    stop: AfterMatch,
}

impl RuleWords {
    /// What the rule does, in the order it does it.
    fn actions(&self) -> Vec<RuleAction> {
        let when = |asked: bool, action: RuleAction| asked.then_some(action);
        let mut actions: Vec<RuleAction> = Vec::new();
        actions.extend(when(self.read, RuleAction::MarkRead));
        actions.extend(when(self.unread, RuleAction::MarkUnread));
        actions.extend(when(self.star, RuleAction::Star));
        actions.extend(self.label.iter().cloned().map(RuleAction::Label));
        actions.extend(self.folder.iter().cloned().map(RuleAction::File));
        actions.extend(when(self.archive, RuleAction::Archive));
        actions.extend(when(self.spam, RuleAction::Spam));
        actions.extend(when(self.trash, RuleAction::Trash));
        actions.extend(when(self.notify, RuleAction::Notify));
        actions.extend(self.forward.iter().cloned());
        actions.extend(self.reply.iter().cloned().map(RuleAction::Reply));
        actions
    }
}

impl From<&Rules> for RulesCmd {
    fn from(rules: &Rules) -> Self {
        let set = |rule: &Named, state| RulesCmd::Set {
            name: rule.name.clone(),
            account: rule.account.clone(),
            state,
        };
        match &rules.verb {
            None => RulesCmd::List {
                account: rules.account.clone(),
            },
            Some(RulesCommand::List { account }) => RulesCmd::List {
                account: account.clone(),
            },
            Some(RulesCommand::Add(words)) => RulesCmd::Add {
                name: words.rule.name.clone(),
                account: words.rule.account.clone(),
                query: words.query.join(" "),
                actions: words.actions(),
                after: words.stop,
            },
            Some(RulesCommand::Remove(rule)) => RulesCmd::Remove {
                name: rule.name.clone(),
                account: rule.account.clone(),
            },
            Some(RulesCommand::Enable(rule)) => set(rule, RuleState::Enabled),
            Some(RulesCommand::Disable(rule)) => set(rule, RuleState::Disabled),
            Some(RulesCommand::Move { rule, to }) => RulesCmd::Move {
                name: rule.name.clone(),
                account: rule.account.clone(),
                step: match to {
                    Way::Up => Step::Up,
                    Way::Down => Step::Down,
                },
            },
            Some(RulesCommand::Run {
                rule,
                folder,
                batch,
            }) => RulesCmd::Run {
                name: rule.name.clone(),
                account: rule.account.clone(),
                folder: folder.clone(),
                batch: *batch,
            },
        }
    }
}

/// `mailo sieve …`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Sieve {
    #[command(subcommand)]
    pub verb: Option<SieveCommand>,
    /// The account, when there is more than one
    #[arg(long, value_name = "ADDRESS")]
    pub account: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum SieveCommand {
    /// What the server runs, and whether it is what mailo would put there
    Status {
        /// The account, when there is more than one
        #[arg(long, value_name = "ADDRESS")]
        account: Option<String>,
    },
    /// Install the rules the server can run, and the vacation reply, as the active script
    Push {
        /// The account, when there is more than one
        #[arg(long, value_name = "ADDRESS")]
        account: Option<String>,
        /// Switch off a script made elsewhere
        #[arg(long = "replace-active", action = ArgAction::SetTrue,
              value_parser = flag(Takeover::Refuse, Takeover::Replace))]
        takeover: Takeover,
    },
}

impl From<&Sieve> for SieveCmd {
    fn from(sieve: &Sieve) -> Self {
        match &sieve.verb {
            None => SieveCmd::Status {
                account: sieve.account.clone(),
            },
            Some(SieveCommand::Status { account }) => SieveCmd::Status {
                account: account.clone(),
            },
            Some(SieveCommand::Push { account, takeover }) => SieveCmd::Push {
                account: account.clone(),
                takeover: *takeover,
            },
        }
    }
}

/// `mailo vacation …`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Away {
    #[command(subcommand)]
    pub verb: Option<AwayCommand>,
    /// The account, when there is more than one
    #[arg(long, value_name = "ADDRESS")]
    pub account: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum AwayCommand {
    /// The away reply, and whether it is being sent
    Show {
        /// The account, when there is more than one
        #[arg(long, value_name = "ADDRESS")]
        account: Option<String>,
    },
    /// Answer mail with an away reply
    On {
        /// The account, when there is more than one
        #[arg(long, value_name = "ADDRESS")]
        account: Option<String>,
        #[arg(long, value_parser = NonEmptyStringValueParser::new())]
        subject: String,
        /// The file that holds the reply's text
        #[arg(long, value_name = "FILE")]
        body_file: PathBuf,
        /// Answer each sender once in this many days
        #[arg(long, default_value_t = Vacation::DEFAULT_DAYS,
              value_parser = clap::value_parser!(u16).range(1..))]
        days: u16,
        /// When it starts: 2026-10-08, or 2026-10-08T09:00
        #[arg(long, value_name = "DATE")]
        from: Option<String>,
        /// The day you are back
        #[arg(long, value_name = "DATE")]
        until: Option<String>,
    },
    /// Stop answering
    Off {
        /// The account, when there is more than one
        #[arg(long, value_name = "ADDRESS")]
        account: Option<String>,
    },
}

impl From<&Away> for VacationCmd {
    fn from(away: &Away) -> Self {
        match &away.verb {
            None => VacationCmd::Show {
                account: away.account.clone(),
            },
            Some(AwayCommand::Show { account }) => VacationCmd::Show {
                account: account.clone(),
            },
            Some(AwayCommand::Off { account }) => VacationCmd::Off {
                account: account.clone(),
            },
            Some(AwayCommand::On {
                account,
                subject,
                body_file,
                days,
                from,
                until,
            }) => VacationCmd::On {
                account: account.clone(),
                subject: subject.clone(),
                body_file: body_file.clone(),
                days: *days,
                from: from.clone(),
                until: until.clone(),
            },
        }
    }
}

/// `rules …`: run it, and say what it did. A `rules run` reports each batch on stderr as it goes.
pub async fn run(
    store: &Store,
    accounts: &mail_logic::accounts::Accounts,
    command: &Rules,
    now: Timestamp,
) -> Result<String, CoreError> {
    let done = mail_core::rules::run(
        store,
        accounts,
        &command.into(),
        now,
        &mut |batch: RunProgress| {
            eprintln!("  {} looked at, {} matched", batch.examined, batch.matched);
        },
    )
    .await?;
    Ok(rules_text(&done))
}

/// What a rules command did, for the terminal.
pub fn rules_text(done: &RulesDone) -> String {
    match done {
        RulesDone::Listed(accounts) => listing(accounts),
        RulesDone::Added {
            name,
            address,
            server_can_run,
        } => {
            let mut out = format!("added rule {name:?} on {address}\n");
            if *server_can_run {
                out.push_str(
                    "  it runs here on each sync; `mailo sieve push` also puts it on the server\n",
                );
            }
            out
        }
        RulesDone::Removed { name, address } => {
            format!("removed rule {name:?} from {address}\n")
        }
        RulesDone::Set { name, state } => format!(
            "rule {name:?} {}\n",
            match state {
                RuleState::Enabled => "enabled",
                RuleState::Disabled => "disabled",
            }
        ),
        RulesDone::Moved { name, step } => format!(
            "rule {name:?} moved {}\n",
            match step {
                Step::Up => "up",
                Step::Down => "down",
            }
        ),
        RulesDone::Ran {
            name,
            examined,
            matched,
            queued,
        } => {
            let mut out = format!(
                "rule {name:?}: {examined} message(s) looked at, {matched} matched, {queued} change(s) queued for the server\n"
            );
            if *queued > 0 {
                out.push_str("  they reach the server on the next `mailo sync`\n");
            }
            out
        }
    }
}

fn listing(accounts: &[AccountRules]) -> String {
    if accounts.is_empty() {
        return "no rules. Add one with: mailo rules add NAME <search> --archive\n".to_owned();
    }
    let mut out = String::new();
    for account in accounts {
        putln!(out, "{}:", account.address);
        for listed in &account.rules {
            putln!(out, "{}", line(&listed.rule, &listed.condition));
        }
    }
    out
}

/// One rule as `rules list` prints it.
fn line(rule: &Rule, condition: &str) -> String {
    let state = match rule.state {
        RuleState::Enabled => "",
        RuleState::Disabled => " (disabled)",
    };
    let mut actions: Vec<String> = rule.actions.iter().map(action).collect();
    if rule.after == AfterMatch::Stop {
        actions.push("stop".to_owned());
    }
    format!(
        "  {}. {}{state}: {condition} → {}",
        rule.position,
        rule.name,
        actions.join(", ")
    )
}

fn action(action: &RuleAction) -> String {
    match action {
        RuleAction::Label(name) => format!("label {name}"),
        RuleAction::File(path) => format!("move to {path}"),
        RuleAction::Archive => "archive".to_owned(),
        RuleAction::Trash => "trash".to_owned(),
        RuleAction::Spam => "spam".to_owned(),
        RuleAction::MarkRead => "mark read".to_owned(),
        RuleAction::Star => "star".to_owned(),
        RuleAction::MarkUnread => "mark unread".to_owned(),
        RuleAction::Notify => "notify".to_owned(),
        RuleAction::Forward(to) => format!("forward to {to}"),
        RuleAction::Reply(template) => format!("reply with {template}"),
    }
}

/// `vacation …`: run it, and say what it did.
pub async fn run_vacation(mail: &Mail, command: &Away) -> Result<String, CoreError> {
    mail.rules()
        .run_vacation(&command.into())
        .await
        .map(|done| vacation_text(&done, mail.environment().hours))
}

/// `sieve …`: run it, and say what it did.
pub async fn run_sieve(mail: &Mail, command: &Sieve) -> Result<String, CoreError> {
    mail.rules()
        .run_sieve(&command.into())
        .await
        .map(|done| sieve_text(&done))
}

/// What a vacation command did, for the terminal.
pub fn vacation_text(done: &VacationDone, clock: mail_logic::when::HourCycle) -> String {
    match done {
        VacationDone::Show {
            address,
            vacation,
            server,
        } => match (vacation, server) {
            (None, ServerOff::Told) => format!("{address}: no vacation reply\n"),
            (None, ServerOff::NotYet) => format!(
                "{address}: vacation reply off here, but the server may still be replying\n  \
                 `mailo vacation off` tells it again\n"
            ),
            (Some(kept), _) => shown(kept, clock),
        },
        VacationDone::On { kept, pushed } => {
            let mut out = shown(kept, clock);
            out.push_str(&push_text(pushed, "mailo sieve push"));
            out
        }
        VacationDone::Off { address, pushed } => {
            let mut out = format!("{address}: vacation reply off\n");
            if let Some(pushed) = pushed {
                out.push_str(&push_text(pushed, "mailo vacation off"));
            }
            out
        }
    }
}

fn shown(kept: &KeptVacation, clock: mail_logic::when::HourCycle) -> String {
    let v = &kept.vacation;
    let mut out = format!("{}: vacation reply {:?}", kept.address, v.subject);
    // Shown, not read back: `--from` and `--until` are typed afresh, so this follows the clock.
    let when = |t: Timestamp| {
        mail_logic::when::stamp(
            t,
            &jiff::tz::TimeZone::system(),
            mail_logic::when::Stamp::Full,
            clock,
        )
    };
    match (v.during.from, v.during.to) {
        (None, None) => out.push_str(", from now until turned off"),
        (Some(a), None) => out.push_str(&format!(", from {}", when(a))),
        (None, Some(b)) => out.push_str(&format!(", until {}", when(b))),
        (Some(a), Some(b)) => out.push_str(&format!(", {} to {}", when(a), when(b))),
    }
    put!(out, ", once every {} day(s) per sender", v.days);
    if !kept.in_effect {
        out.push_str(" (not in effect now)");
    }
    out.push('\n');
    out
}

/// A push after a change, said either way: kept here is not the same as running there.
/// `again` is the command that tries once more.
fn push_text(pushed: &PushDone, again: &str) -> String {
    match pushed {
        PushDone::Pushed { address, pushed } => said(address, pushed),
        PushDone::Set { address, on } => format!(
            "{address}: set on the server, which sends it{}\n",
            match on {
                AwayServer::Jmap => " (JMAP's vacation response)",
                AwayServer::Graph => {
                    " (Exchange's automatic replies)\n  only your contacts, and people in your \
                     organisation, are answered"
                }
                AwayServer::Sieve => "",
            }
        ),
        PushDone::NotPushed(why) => {
            format!("  kept here, but not on the server yet: {why}\n  `{again}` tries again\n")
        }
    }
}

/// What a sieve command did, for the terminal.
pub fn sieve_text(done: &SieveDone) -> String {
    match done {
        SieveDone::Pushed { address, pushed } => said(address, pushed),
        SieveDone::Status(status) => status_text(status),
    }
}

fn status_text(status: &SieveStatus) -> String {
    let mut out = format!(
        "{}: ManageSieve at {}:{}{}\n  extensions: {}\n",
        status.address,
        status.host,
        status.port,
        status
            .implementation
            .as_ref()
            .map(|i| format!(" ({i})"))
            .unwrap_or_default(),
        status.extensions.join(" ")
    );
    if status.scripts.is_empty() {
        out.push_str("  no scripts\n");
    }
    for script in &status.scripts {
        putln!(
            out,
            "  script {:?}{}",
            script.name,
            if script.active { " (active)" } else { "" }
        );
    }
    let current = match status.script {
        ScriptState::UpToDate => "up to date",
        ScriptState::NothingToRun => "up to date: nothing to run there",
        ScriptState::OutOfDate => {
            "out of date: `mailo sieve push` installs the rules as they are now"
        }
    };
    putln!(out, "  this client's script: {current}");
    for (name, why) in &status.local_only {
        putln!(out, "  {name:?} runs in this client only: {why}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::{AfterMatch, RuleAction, RuleState};

    use crate::cli::Command;
    use crate::cli::command::tests::typed;

    fn rules(line: &str) -> Result<RulesCmd, String> {
        match typed(&format!("rules {line}"))? {
            Command::Rules(rules) => Ok((&rules).into()),
            other => panic!("{other:?}"),
        }
    }

    fn sieve(line: &str) -> Result<SieveCmd, String> {
        match typed(&format!("sieve {line}"))? {
            Command::Sieve(sieve) => Ok((&sieve).into()),
            other => panic!("{other:?}"),
        }
    }

    fn vacation(line: &str) -> Result<VacationCmd, String> {
        match typed(&format!("vacation {line}"))? {
            Command::Vacation(away) => Ok((&away).into()),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn every_rules_form_parses_to_what_it_says() {
        let cases: Vec<(&str, RulesCmd)> = vec![
            ("", RulesCmd::List { account: None }),
            (
                "list --account me@example.test",
                RulesCmd::List {
                    account: Some("me@example.test".into()),
                },
            ),
            (
                "add Bills from:bank.example subject:statement --read --label Money --folder Money/Bills --stop",
                RulesCmd::Add {
                    name: "Bills".into(),
                    account: None,
                    query: "from:bank.example subject:statement".into(),
                    actions: vec![
                        RuleAction::MarkRead,
                        RuleAction::Label("Money".into()),
                        RuleAction::File("Money/Bills".into()),
                    ],
                    after: AfterMatch::Stop,
                },
            ),
            (
                // Flags and words may be mixed: every word that is not a flag's is the condition.
                "add News --archive from:lists.example --account me@example.test -is:starred --star",
                RulesCmd::Add {
                    name: "News".into(),
                    account: Some("me@example.test".into()),
                    query: "from:lists.example -is:starred".into(),
                    actions: vec![RuleAction::Star, RuleAction::Archive],
                    after: AfterMatch::Continue,
                },
            ),
            (
                "add Junk in:inbox has:attachment --spam --trash",
                RulesCmd::Add {
                    name: "Junk".into(),
                    account: None,
                    query: "in:inbox has:attachment".into(),
                    actions: vec![RuleAction::Spam, RuleAction::Trash],
                    after: AfterMatch::Continue,
                },
            ),
            (
                "remove Bills",
                RulesCmd::Remove {
                    name: "Bills".into(),
                    account: None,
                },
            ),
            (
                "enable Bills --account me@example.test",
                RulesCmd::Set {
                    name: "Bills".into(),
                    account: Some("me@example.test".into()),
                    state: RuleState::Enabled,
                },
            ),
            (
                "disable Bills",
                RulesCmd::Set {
                    name: "Bills".into(),
                    account: None,
                    state: RuleState::Disabled,
                },
            ),
            (
                "run Bills",
                RulesCmd::Run {
                    name: "Bills".into(),
                    account: None,
                    folder: None,
                    batch: 200,
                },
            ),
            (
                "run Bills --batch 50",
                RulesCmd::Run {
                    name: "Bills".into(),
                    account: None,
                    folder: None,
                    batch: 50,
                },
            ),
            (
                "run Bills --in Lists/Rust",
                RulesCmd::Run {
                    name: "Bills".into(),
                    account: None,
                    folder: Some("Lists/Rust".into()),
                    batch: 200,
                },
            ),
        ];
        for (line, want) in cases {
            assert_eq!(rules(line), Ok(want), "rules {line}");
        }
    }

    #[test]
    fn a_rules_command_that_cannot_mean_anything_is_refused() {
        for line in [
            "add",
            "add --archive",
            // No condition: a rule over every message is not written by accident.
            "add Everything --archive",
            // Nothing to do.
            "add Quiet from:x",
            "add Bad from:x --label",
            "add Bad from:x --frobnicate",
            "remove",
            "run Bills --batch 0",
            "run Bills --in",
            "add Bad from:x --forward",
            "enable a b",
            "frobnicate",
        ] {
            assert!(rules(line).is_err(), "rules {line}");
        }
    }

    #[test]
    fn sieve_and_vacation_parse_to_what_they_say() {
        assert_eq!(sieve(""), Ok(SieveCmd::Status { account: None }));
        assert_eq!(
            sieve("push --replace-active --account me@example.test"),
            Ok(SieveCmd::Push {
                account: Some("me@example.test".into()),
                takeover: Takeover::Replace,
            })
        );
        assert_eq!(
            sieve("push"),
            Ok(SieveCmd::Push {
                account: None,
                takeover: Takeover::Refuse,
            })
        );
        assert!(sieve("status --replace-active").is_err());
        assert!(sieve("frobnicate").is_err());

        assert_eq!(
            vacation(
                "on --subject Away --body-file away.txt --days 3 --from 2026-10-01 --until 2026-10-08T09:00"
            ),
            Ok(VacationCmd::On {
                account: None,
                subject: "Away".into(),
                body_file: "away.txt".into(),
                days: 3,
                from: Some("2026-10-01".into()),
                until: Some("2026-10-08T09:00".into()),
            })
        );
        assert_eq!(
            vacation("on --subject Away --body-file away.txt"),
            Ok(VacationCmd::On {
                account: None,
                subject: "Away".into(),
                body_file: "away.txt".into(),
                days: 7,
                from: None,
                until: None,
            })
        );
        assert_eq!(
            vacation("off --account me@example.test"),
            Ok(VacationCmd::Off {
                account: Some("me@example.test".into())
            })
        );
        assert_eq!(vacation(""), Ok(VacationCmd::Show { account: None }));
        for line in [
            "on --body-file away.txt",
            "on --subject Away",
            "on --subject Away --body-file a --days 0",
            "on --subject Away --body-file a --days many",
            "maybe",
        ] {
            assert!(vacation(line).is_err(), "vacation {line}");
        }
    }

    #[test]
    fn a_reply_exchange_sends_says_who_outside_is_answered() {
        let text = push_text(
            &PushDone::Set {
                address: "me@example.test".into(),
                on: AwayServer::Graph,
            },
            "mailo vacation off",
        );
        assert!(
            text.contains("only your contacts, and people in your organisation, are answered"),
            "{text}"
        );
    }
}
