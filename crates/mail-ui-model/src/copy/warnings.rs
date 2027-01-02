//! The warning at the head of a message, the question before a link that names another site, and
//! Report Phishing.

use mail_logic::trust::warnings::Finding;

/// What one finding says: what is wrong, naming the real address or site, and what to do.
pub fn said(finding: &Finding) -> (String, String) {
    match finding {
        Finding::ImitatesSender { name, address } => (
            format!("This may not be from {name}"),
            format!(
                "It was sent from {address}. Don't sign in or pay through it; go to {name}'s own site."
            ),
        ),
        Finding::ImitatesDomain { real, address } => (
            format!("{address} isn’t at {real}"),
            "The domain only looks like it. Check with them another way before acting.".to_owned(),
        ),
        Finding::ImitatesContact { name, address } => (
            format!("This may not be {name}"),
            format!("It was sent from {address}. Ask them another way before acting."),
        ),
        Finding::ImitatesOrganisation { domain, address } => (
            format!("This isn’t from {domain}"),
            format!(
                "It was sent from {address}, a public mail address. Check with your organisation before acting."
            ),
        ),
        Finding::LinkLies { goes_to, claims } => (
            format!("A link goes to {goes_to}, not {claims}"),
            "You will be asked before it opens. Don't sign in there.".to_owned(),
        ),
        Finding::NameHoldsAddress { shown, address } => (
            format!("This was sent from {address}, not {shown}"),
            "The sender's name shows a different address. Check before you reply or act."
                .to_owned(),
        ),
        Finding::FailedChecks { sender, address } => (
            super::errors::may_not_be_from(sender),
            format!("{address} failed your mail server's checks. Check with them before acting."),
        ),
        Finding::RepliesElsewhere { reply_to, address } => (
            format!("A reply would go to {reply_to}"),
            format!("Not to {address}. Check the address before you reply."),
        ),
    }
}

/// The button that shows the findings under the worst one.
pub fn show_more(count: usize) -> String {
    format!("Show {count} More")
}

pub const SHOW_FEWER: &str = "Show Less";
pub const SENDER_IS_FINE: &str = "This Sender Is Fine";

pub const REPORTED: &str = "You reported this as phishing";
pub const REPORTED_DETAIL: &str = "Its links and remote pictures stay off.";

/// The question's title.
pub fn goes_to(site: &str) -> String {
    format!("This Link Goes to {site}")
}

/// The question's body.
pub fn named_but_goes(claims: &str, href: &str) -> String {
    format!("Its text names {claims}, but it opens {href}. If you didn’t expect this, cancel.")
}

pub const OPEN_ANYWAY: &str = "Open Link";

pub const REPORT_TITLE: &str = "Report as Phishing?";
pub const REPORT_BODY: &str = "It moves to Spam, your junk filter learns from it, and it is marked as phishing where your mail server keeps that. Nothing is sent to the sender or anyone else; only your mail provider learns of it.";
pub const REPORT: &str = "Report";
pub const REPORT_AND_BLOCK: &str = "Report and Block Sender";
pub fn not_reported(why: &str) -> String {
    super::because("Couldn’t report that", why)
}

pub const REPORTED_TOAST: &str = "Reported as phishing and moved to Spam";
pub const WITHDRAWN_TOAST: &str = "No longer reported as phishing";
pub fn not_withdrawn(why: &str) -> String {
    super::because("Couldn’t take that report back", why)
}
pub const REPORTED_AND_BLOCKED: &str = "Reported as phishing and blocked the sender";
