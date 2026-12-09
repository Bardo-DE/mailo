//! What `mailo unsubscribe` says: the ways out a message offers, and what taking one did.

use email_headers::Unsubscribe;
use mail_core::error::CoreError;
use mail_core::message::MessageError;
use mail_logic::unsubscribe::{Found, Outcome};

/// Every way out the message offers, and which one `mailo unsubscribe` would take.
pub fn describe(found: &Found) -> String {
    let mut out = String::new();
    if let Some(id) = &found.list.list_id {
        match &id.description {
            Some(description) => {
                putln!(out, "list    {description} <{}>", id.id);
            }
            None => {
                putln!(out, "list    <{}>", id.id);
            }
        }
    }
    putln!(out, "message {}", found.message);
    if found.list.unsubscribe.is_empty() {
        putln!(out, "\n{}", CoreError::from(MessageError::NothingOffered));
        return out;
    }
    let preferred = found.list.preferred();
    out.push('\n');
    for method in &found.list.unsubscribe {
        let mark = if Some(method) == preferred { "*" } else { " " };
        putln!(out, "{mark} {}", method_line(method));
    }
    putln!(
        out,
        "\n* is what `mailo unsubscribe {}` does",
        found.message
    );
    out
}

fn method_line(method: &Unsubscribe) -> String {
    match method {
        Unsubscribe::OneClick { url } => format!("one-click  POST {url}"),
        Unsubscribe::Mailto(mailto) => {
            let to: Vec<&str> = mailto.to.iter().map(String::as_str).collect();
            let mut line = format!("mail       to {}", to.join(", "));
            if !mailto.subject.is_empty() {
                put!(line, ", subject {:?}", mailto.subject);
            }
            line
        }
        Unsubscribe::Web { url } => format!("web page   {url} (shown, not opened)"),
    }
}

/// What taking the way out did, as the command says it.
pub fn report(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Unsubscribed { url } => {
            format!("unsubscribed: the list's server at {url} accepted it\n")
        }
        Outcome::Queued { draft } => {
            format!("queued an unsubscribe message ({draft}); it leaves on the next `mailo sync`\n")
        }
        Outcome::Page { url } => format!(
            "this list can only be left on its web page, which mailo does not open:\n  {url}\n"
        ),
    }
}
