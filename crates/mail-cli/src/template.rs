//! What the template commands say: the template kept, the draft started from one, and the list.

use mail_domain::{Address, Draft, Template};

/// `mailo template save`.
pub fn saved(kept: &Template) -> String {
    format!(
        "template {}\n  name    {}\n\nstart a message from it with: mailo template use {}\n",
        kept.id, kept.name, kept.id
    )
}

/// `mailo template use`: the new draft's id first, on a line of its own.
pub fn started(draft: &Draft) -> String {
    let mut out = format!("draft {}\n", draft.id);
    putln!(out, "  to      {}", addresses(&draft.to));
    putln!(
        out,
        "  subject {}",
        mail_domain::subject_or_none(&draft.subject)
    );
    if draft.to.is_empty() && draft.cc.is_empty() && draft.bcc.is_empty() {
        putln!(
            out,
            "\nthe template names nobody to send to: start it again with --to someone@example.com"
        );
    } else {
        putln!(out, "\nsend it with: mailo send {}", draft.id);
    }
    out
}

/// `mailo template list`, from `(account address, template)` pairs.
pub fn listed(all: &[(String, Template)]) -> String {
    if all.is_empty() {
        return "no templates. Keep a draft as one with: mailo template save <draft-id>\n"
            .to_owned();
    }
    let mut out = String::new();
    for (address, template) in all {
        putln!(
            out,
            "{}  {}  ({}) {}",
            template.id,
            template.name,
            address,
            mail_domain::subject_or_none(&template.subject)
        );
    }
    out
}

fn addresses(list: &[Address]) -> String {
    list.iter()
        .map(|a| a.email.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}
