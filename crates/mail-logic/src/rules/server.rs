//! Where an account's rules and away reply are kept on its server, and the values that go with
//! them: a typed date as an instant, the reply as the account would send it, and what a server is
//! still owed and when it is next tried. Talking to the server is `mail_core::rules::server`.

use crate::accounts::Configured;
use crate::snooze::TimeError;
use jiff::Timestamp;
use jiff::civil::{Date, DateTime, Time};
use mail_domain::retry::backoff;
use mail_domain::{AccountPlan, DateRange, Incoming, IsDefault, Retry, Vacation};
use mail_proto::sieve::{NoSieve, endpoint};
use std::time::Duration;

/// A date or a date and time, in `zone`, as an instant.
pub fn instant(text: &str, zone: &jiff::tz::TimeZone) -> Result<Timestamp, TimeError> {
    let local = DateTime::strptime("%Y-%m-%dT%H:%M", text)
        .or_else(|_| DateTime::strptime("%Y-%m-%d %H:%M", text))
        .or_else(|_| Date::strptime("%Y-%m-%d", text).map(|d| d.to_datetime(Time::midnight())))
        .map_err(|_| TimeError::NotADate {
            text: text.to_owned(),
        })?;
    zone.to_timestamp(local)
        .map_err(|_| TimeError::NoSuchInstant {
            text: text.to_owned(),
        })
}

/// The reply as the account would send it: to mail addressed to any of its addresses, from its
/// usual one.
pub fn vacation_for(
    account: &Configured,
    subject: &str,
    body: &str,
    days: u16,
    during: DateRange,
) -> Vacation {
    let mut addresses = vec![account.address.to_lowercase()];
    for identity in &account.plan.identities {
        let address = identity.from.email.key();
        if !addresses.contains(&address) {
            addresses.push(address);
        }
    }
    let from = account
        .plan
        .identities
        .iter()
        .find(|i| i.default == IsDefault::Default)
        .map(|i| i.from.email.to_string());
    Vacation {
        account: account.id.clone(),
        subject: subject.to_owned(),
        body: body.to_owned(),
        days,
        addresses,
        from,
        during,
    }
}

/// Where an account's vacation reply is kept on its server, which sends it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AwayServer {
    /// In this client's Sieve script, beside the rules.
    Sieve,
    /// The account's `VacationResponse`, where JMAP keeps it.
    Jmap,
    /// Exchange's automatic replies, through Microsoft Graph's mailbox settings.
    Graph,
}

/// Where `plan`'s vacation reply goes, or why it has nowhere to go.
pub fn away_server(plan: &AccountPlan) -> Result<AwayServer, NoSieve> {
    match plan.incoming {
        Incoming::Jmap { .. } => Ok(AwayServer::Jmap),
        Incoming::Graph => Ok(AwayServer::Graph),
        _ => endpoint(plan).map(|_| AwayServer::Sieve),
    }
}

/// What a server keeps a copy of that this client changes: the two things it can be owed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerCopy {
    /// The rules, in this client's Sieve script.
    Rules,
    /// The vacation reply, on or off ([`AwayServer`]).
    Reply,
}

/// Whether `plan`'s server keeps a `copy` at all. One that keeps none is owed nothing.
pub fn server_keeps(copy: ServerCopy, plan: &AccountPlan) -> bool {
    match copy {
        ServerCopy::Rules => endpoint(plan).is_ok(),
        ServerCopy::Reply => away_server(plan).is_ok(),
    }
}

/// Why a server does not hold what is kept here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// It was not taken: what was said of it, as one line fit to show.
    Said(String),
    /// Another script, by this name, is the active one.
    OtherScript(String),
    /// The server's Sieve sends no vacation reply.
    NoVacation,
    /// The reply has yet to begin and the server cannot start one by date.
    ReplyNotBegun,
    /// Nothing answered where a Sieve service would be, and nothing ever has. Where to look is
    /// only a guess ([`endpoint`]), so there is likely no such service.
    NoService,
}

impl Refusal {
    /// Whether the person is told that the server does not hold `copy`. Rules run here whatever
    /// the server does, so having nowhere to put them is no fault. A reply nobody sends is one.
    pub fn is_fault(&self, copy: ServerCopy) -> bool {
        match (self, copy) {
            (Refusal::NoService, ServerCopy::Rules) => false,
            (_, ServerCopy::Rules | ServerCopy::Reply) => true,
        }
    }
}

/// Whether a send that failed got as far as the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    Answered,
    /// No connection, or none that could be secured, or no answer on it.
    NotReached,
}

/// What is known of the service a copy goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum History {
    /// It has taken something from this client.
    Taken,
    NeverTaken,
    /// It has never taken anything, and was found not to be there.
    FoundNone,
}

/// Whether the account's mail server was reached a moment before the send: what tells a service
/// that is not there from a computer that is offline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailServer {
    JustReached,
    Unproven,
}

/// What was being sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sent {
    /// Something kept here.
    Kept,
    /// That the reply is switched off, with none kept here.
    Off,
}

/// A send that failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// Its words.
    pub said: String,
    pub retry: Retry,
    pub reach: Reach,
    pub mail: MailServer,
    pub sent: Sent,
}

/// What is kept of a send that failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The server is still owed it, for this reason, and it is next tried then.
    Owed(Refusal, Again),
    /// There is no service there, so nothing on it to switch off.
    NothingOwed,
}

/// How long between tries at a service that has never been there.
const NO_SERVICE_WAIT: jiff::SignedDuration = jiff::SignedDuration::from_hours(24);

/// What a `failure` comes to, the `failures`th in a row. A service that has never taken anything
/// is judged not there only with the mail server just reached, and then tried seldom; switching a
/// reply off is given up once that has been found twice. Anything else is tried as [`again`] says.
pub fn failed(failure: Failure, history: History, failures: u32, now: Timestamp) -> Verdict {
    let Failure {
        said,
        retry,
        reach,
        mail,
        sent,
    } = failure;
    match (reach, history, mail, sent) {
        (Reach::NotReached, History::FoundNone, MailServer::JustReached, Sent::Off) => {
            Verdict::NothingOwed
        }
        (Reach::NotReached, History::NeverTaken, MailServer::JustReached, _)
        | (Reach::NotReached, History::FoundNone, _, _) => {
            // a wait past the end of time is one that never comes
            let next = match now.checked_add(NO_SERVICE_WAIT) {
                Ok(at) => Again::At(at),
                Err(_) => Again::Never,
            };
            Verdict::Owed(Refusal::NoService, next)
        }
        (Reach::NotReached, History::NeverTaken, MailServer::Unproven, _)
        | (Reach::NotReached, History::Taken, _, _)
        | (Reach::Answered, _, _, _) => {
            Verdict::Owed(Refusal::Said(said), again(&retry, failures, now))
        }
    }
}

/// When what a server did not take is next sent without anybody asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Again {
    /// At the next pass.
    Now,
    /// At the first pass from this time.
    At(Timestamp),
    /// Not until it changes here or the account signs in again.
    Never,
}

/// What a server is owed: a copy that is not the one kept here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owed {
    /// How often in a row sending it has failed.
    pub failures: u32,
    pub again: Again,
    /// Why the server does not hold it, once it has been tried. `None` while it has not.
    pub refused: Option<Refusal>,
}

impl Owed {
    /// Whether a pass at `now` sends it.
    pub fn due(&self, now: Timestamp) -> bool {
        match self.again {
            Again::Now => true,
            Again::At(at) => at <= now,
            Again::Never => false,
        }
    }
}

/// The first wait after a server did not take something, and the longest.
const FIRST_WAIT: Duration = Duration::from_secs(60);
const LONGEST_WAIT: Duration = Duration::from_secs(6 * 60 * 60);

/// When to send again what failed for the `failures`th time in a row and asks for `retry`. A
/// server that refused for good is not asked again by itself. A refused sign-in is waited out
/// rather than given up, since signing in again is what mends it.
pub fn again(retry: &Retry, failures: u32, now: Timestamp) -> Again {
    let asked = match retry {
        Retry::Fatal => return Again::Never,
        Retry::After(wait) => *wait,
        _ => Duration::ZERO,
    };
    let wait = backoff(failures, FIRST_WAIT, LONGEST_WAIT).max(asked);
    let at = jiff::SignedDuration::try_from(wait).and_then(|wait| now.checked_add(wait));
    match at {
        Ok(at) => Again::At(at),
        // a wait past the end of time is one that never comes
        Err(_) => Again::Never,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_is_waited_out_longer_each_time_and_one_for_good_is_not_retried() {
        let now = Timestamp::UNIX_EPOCH;
        let after = |secs| Again::At(now + jiff::SignedDuration::from_secs(secs));
        assert_eq!(again(&Retry::Now, 1, now), after(60));
        assert_eq!(again(&Retry::NeedsReauth, 3, now), after(240));
        assert_eq!(again(&Retry::Now, 40, now), after(6 * 60 * 60));
        let day = Duration::from_secs(24 * 60 * 60);
        assert_eq!(again(&Retry::After(day), 1, now), after(24 * 60 * 60));
        assert_eq!(again(&Retry::Fatal, 1, now), Again::Never);
    }

    #[test]
    fn what_is_owed_is_due_as_its_wait_says() {
        let now = Timestamp::UNIX_EPOCH;
        let later = now + jiff::SignedDuration::from_secs(1);
        let owed = |again| Owed {
            failures: 1,
            again,
            refused: None,
        };
        assert!(owed(Again::Now).due(now));
        assert!(!owed(Again::At(later)).due(now));
        assert!(owed(Again::At(later)).due(later));
        assert!(!owed(Again::Never).due(later));
    }

    fn unreached(history: History, mail: MailServer, sent: Sent) -> Verdict {
        let failure = Failure {
            said: "no".to_owned(),
            retry: Retry::Now,
            reach: Reach::NotReached,
            mail,
            sent,
        };
        failed(failure, history, 1, Timestamp::UNIX_EPOCH)
    }

    fn no_service() -> Verdict {
        let day = Timestamp::UNIX_EPOCH + jiff::SignedDuration::from_hours(24);
        Verdict::Owed(Refusal::NoService, Again::At(day))
    }

    fn as_usual() -> Verdict {
        let next = again(&Retry::Now, 1, Timestamp::UNIX_EPOCH);
        Verdict::Owed(Refusal::Said("no".to_owned()), next)
    }

    #[test]
    fn no_service_is_judged_only_with_the_mail_server_just_reached() {
        use History::{FoundNone, NeverTaken, Taken};
        use MailServer::{JustReached, Unproven};
        assert_eq!(unreached(NeverTaken, JustReached, Sent::Kept), no_service());
        // Offline looks the same from here, so it is tried again soon.
        assert_eq!(unreached(NeverTaken, Unproven, Sent::Kept), as_usual());
        assert_eq!(unreached(FoundNone, Unproven, Sent::Kept), no_service());
        assert_eq!(unreached(Taken, JustReached, Sent::Kept), as_usual());
        assert!(!Refusal::NoService.is_fault(ServerCopy::Rules));
        assert!(Refusal::NoService.is_fault(ServerCopy::Reply));
    }

    #[test]
    fn switching_off_where_there_is_no_service_is_given_up_once_that_is_found_twice() {
        use History::{FoundNone, NeverTaken, Taken};
        use MailServer::{JustReached, Unproven};
        assert_eq!(unreached(NeverTaken, JustReached, Sent::Off), no_service());
        assert_eq!(
            unreached(FoundNone, JustReached, Sent::Off),
            Verdict::NothingOwed
        );
        // Offline, or on a server that has taken something, the off stays owed.
        assert_eq!(unreached(FoundNone, Unproven, Sent::Off), no_service());
        assert_eq!(unreached(NeverTaken, Unproven, Sent::Off), as_usual());
        assert_eq!(unreached(Taken, JustReached, Sent::Off), as_usual());
    }
}
