//! What a macOS banner carries so that a click on it can be understood later: by the window that
//! is running when it is clicked, which need not be the process that posted it (`mailo watch`
//! posts banners too), and with nothing kept in memory between the post and the click.
//!
//! What the banner opens, whose mail that is and whether it offers Reply ride along in its
//! `userInfo` as text ([`info`]), since the window that hears the click may be another Profile's
//! than the one that posted; a click is the key of what was pressed (the same keys the other platforms' servers
//! report, [`mail_logic::notify::act_for`]) with that text handed back ([`launch`]). Both are pure, so what a
//! click does is tested without a notification centre.

use super::desktop::Launch;
use mail_domain::AccountId;
use mail_domain::ThreadId;
use mail_logic::notify::{DEFAULT_ACTION, Notification, Opens, act_for};
use mail_logic::profile::ProfileId;
use std::collections::HashMap;
use std::fmt::Debug;

/// A banner to post, as the app's notification centre is handed it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Banner {
    pub title: String,
    pub body: String,
    /// A system sound's name; `None` for none.
    pub sound: Option<String>,
    /// The title of the banner's main button, if it has one.
    pub main_button: Option<String>,
    /// Further buttons, `(key, title)`, offered with the main one.
    pub more_buttons: Vec<(String, String)>,
    /// Text that comes back, as it was, with the click ([`info`]).
    pub info: Vec<(String, String)>,
}

/// Where a banner is posted. The notification centre is the app's to reach (it takes platform
/// calls this crate does not make), so the app hands in what posts, and the one that hears the
/// clicks calls [`super::desktop::heard`].
pub trait Posts: Debug + Send + Sync {
    /// Post `banner` and do not wait for it. Nothing to say when there is no centre to post to.
    fn post(&self, banner: &Banner);
}

/// What the person pressed on a banner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pressed {
    /// The banner itself.
    Content,
    /// Its main button.
    Main,
    /// One of the further buttons, by its key.
    More(String),
    /// Anything else (an inline reply, or nothing the banner offered).
    Other,
}

/// A click on a banner: what was pressed, and the text the banner was posted with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Click {
    pub pressed: Pressed,
    pub info: HashMap<String, String>,
}

/// The `userInfo` key of what the banner opens: `thread:<id>`, `inbox:<account>` or
/// `drafts:<account>`.
const OPENS: &str = "mailo.opens";
/// The `userInfo` key present, as `1`, when the banner offers Reply.
const REPLY: &str = "mailo.reply";
/// The `userInfo` key of the Profile whose mail it is, absent for the default one.
const PROFILE: &str = "mailo.profile";

/// What a click on `n`'s banner needs, as the text pairs its `userInfo` holds. `profile` is
/// whose mail `n` is about.
pub fn info(n: &Notification, profile: &ProfileId) -> Vec<(String, String)> {
    let opens = match &n.opens {
        Opens::Thread(thread) => format!("thread:{thread}"),
        Opens::Inbox(account) => format!("inbox:{}", account.as_str()),
        Opens::Drafts(account) => format!("drafts:{}", account.as_str()),
    };
    let mut info = vec![(OPENS.to_owned(), opens)];
    if n.reply {
        info.push((REPLY.to_owned(), "1".to_owned()));
    }
    if !profile.is_default() {
        info.push((PROFILE.to_owned(), profile.as_str().to_owned()));
    }
    info
}

/// What `info` says the banner opens, or `None` for a banner that is not ours or is garbled.
fn opens(info: &HashMap<String, String>) -> Option<Opens> {
    let text = info.get(OPENS)?;
    if let Some(thread) = text.strip_prefix("thread:") {
        // A garbled id is a banner that is not ours: it opens nothing.
        let uuid = uuid::Uuid::parse_str(thread).ok()?;
        return Some(Opens::Thread(ThreadId::from_uuid(uuid)));
    }
    if let Some(account) = text.strip_prefix("drafts:") {
        // As above, for a garbled account.
        return Some(Opens::Drafts(AccountId::parse(account).ok()?));
    }
    let account = text.strip_prefix("inbox:")?;
    // As above, for a garbled account.
    Some(Opens::Inbox(AccountId::parse(account).ok()?))
}

/// The program a click starts: `action` is the key of what was pressed (`None` for anything the
/// banner did not offer), `info` what the banner was posted with. Nothing for a banner that
/// carries no `info` of ours, or a button it never offered.
pub fn launch(action: Option<&str>, info: &HashMap<String, String>) -> Option<Launch> {
    let opens = opens(info)?;
    let reply = info.get(REPLY).is_some_and(|value| value == "1");
    let act = act_for(action?, &opens, reply)?;
    let profile = match info.get(PROFILE) {
        // A garbled id names no Profile, and the default's mail is not what was announced.
        Some(id) => id.parse().ok()?,
        None => ProfileId::default(),
    };
    Some(Launch {
        opens,
        act,
        profile,
    })
}

/// The key a press of the banner itself, or of its main button (Open), reports.
pub const CONTENT: &str = DEFAULT_ACTION;

#[cfg(test)]
mod tests {
    use super::*;
    use mail_logic::notify::{ARCHIVE_ACTION, Act, REPLY_ACTION};

    fn note(opens: Opens, reply: bool) -> Notification {
        Notification {
            account: mail_domain::id::account_id_from_uuid(uuid::Uuid::from_u128(0xacc)),
            summary: "Ada".to_owned(),
            body: "lunch".to_owned(),
            opens,
            reply,
        }
    }

    fn thread() -> Opens {
        Opens::Thread(ThreadId::from_uuid(uuid::Uuid::from_u128(1)))
    }

    fn inbox() -> Opens {
        Opens::Inbox(mail_domain::id::account_id_from_uuid(
            uuid::Uuid::from_u128(0xacc),
        ))
    }

    fn carried(n: &Notification) -> HashMap<String, String> {
        info(n, &ProfileId::default()).into_iter().collect()
    }

    #[test]
    fn a_press_is_understood_from_what_the_banner_carried_and_nothing_else() {
        let reply = carried(&note(thread(), true));
        let plain = carried(&note(thread(), false));
        let summary = carried(&note(inbox(), false));
        let cases = [
            (
                "the banner",
                Some(CONTENT),
                &plain,
                Some((thread(), Act::Open)),
            ),
            (
                "archive",
                Some(ARCHIVE_ACTION),
                &plain,
                Some((thread(), Act::Archive)),
            ),
            (
                "reply offered",
                Some(REPLY_ACTION),
                &reply,
                Some((thread(), Act::Reply)),
            ),
            ("reply not offered", Some(REPLY_ACTION), &plain, None),
            (
                "a summary opens its inbox",
                Some(CONTENT),
                &summary,
                Some((inbox(), Act::Open)),
            ),
            (
                "a summary has no archive",
                Some(ARCHIVE_ACTION),
                &summary,
                None,
            ),
            ("a button never offered", Some("delete"), &plain, None),
            ("an inline reply or nothing", None, &plain, None),
            (
                "a banner that is not ours",
                Some(CONTENT),
                &HashMap::new(),
                None,
            ),
            (
                "a banner with a garbled id",
                Some(CONTENT),
                &HashMap::from([(OPENS.to_owned(), "thread:nope".to_owned())]),
                None,
            ),
        ];
        for (name, action, info, expect) in cases {
            let expect = expect.map(|(opens, act)| Launch {
                opens,
                act,
                profile: ProfileId::default(),
            });
            assert_eq!(launch(action, info), expect, "{name}");
        }
        let work: ProfileId = "1a2b3c4d".parse().unwrap_or_else(|e| panic!("{e}"));
        let at_work = info(&note(thread(), false), &work).into_iter().collect();
        assert_eq!(
            launch(Some(CONTENT), &at_work).map(|launch| launch.profile),
            Some(work)
        );
    }
}
