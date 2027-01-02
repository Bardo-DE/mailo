//! What names a folder or a label by its words, rewritten when it is renamed: rules, saved views
//! and the searches kept as favourites. Each function answers `None` when nothing it was given
//! names what moved, so a caller writes back only what changed.

use mail_domain::{AccountId, Filter, MailboxRef, RuleAction};

/// `filter` with every clause that names a folder of `account` renamed as `renamed` says.
pub fn filter_moved(
    filter: &Filter,
    account: &AccountId,
    renamed: &impl Fn(&str) -> Option<String>,
) -> Option<Filter> {
    let all = |parts: &[Filter]| {
        let moved: Vec<Option<Filter>> = parts
            .iter()
            .map(|part| filter_moved(part, account, renamed))
            .collect();
        moved.iter().any(Option::is_some).then(|| {
            parts
                .iter()
                .zip(moved)
                .map(|(was, now)| now.unwrap_or_else(|| was.clone()))
                .collect::<Vec<_>>()
        })
    };
    match filter {
        Filter::And(parts) => all(parts).map(Filter::And),
        Filter::Or(parts) => all(parts).map(Filter::Or),
        Filter::Not(inner) => {
            filter_moved(inner, account, renamed).map(|inner| Filter::Not(Box::new(inner)))
        }
        Filter::InFolder(mailbox) if mailbox.account == *account => {
            renamed(&mailbox.path).map(|path| {
                Filter::InFolder(MailboxRef {
                    account: account.clone(),
                    path,
                })
            })
        }
        Filter::InFolder(_)
        | Filter::All
        | Filter::Nothing
        | Filter::Account(_)
        | Filter::InMailbox(_)
        | Filter::Read(_)
        | Filter::Starred(_)
        | Filter::HasLabel(_)
        | Filter::From(_)
        | Filter::FromAddress(_)
        | Filter::Vip
        | Filter::To(_)
        | Filter::Cc(_)
        | Filter::Subject(_)
        | Filter::Text(_)
        | Filter::Date(_)
        | Filter::HasAttachment
        | Filter::MailingList
        | Filter::FileName(_)
        | Filter::Snoozed
        | Filter::SnoozeDue
        | Filter::Pinned
        | Filter::Muted
        | Filter::Flag(_)
        | Filter::Larger(_)
        | Filter::Smaller(_)
        | Filter::NewerThan(_)
        | Filter::OlderThan(_)
        | Filter::Category(_) => None,
    }
}

/// `actions` with the label each puts on renamed as `label` says, and the folder each files into
/// as `folder` says.
pub fn actions_renamed(
    actions: &[RuleAction],
    label: &impl Fn(&str) -> Option<String>,
    folder: &impl Fn(&str) -> Option<String>,
) -> Option<Vec<RuleAction>> {
    let mut changed = false;
    let out = actions
        .iter()
        .map(|action| {
            let now = match action {
                RuleAction::Label(name) => label(name).map(RuleAction::Label),
                RuleAction::File(path) => folder(path).map(RuleAction::File),
                RuleAction::Archive
                | RuleAction::Trash
                | RuleAction::Spam
                | RuleAction::MarkRead
                | RuleAction::Star
                | RuleAction::MarkUnread
                | RuleAction::Notify
                | RuleAction::Forward(_)
                | RuleAction::Reply(_) => None,
            };
            changed |= now.is_some();
            now.unwrap_or_else(|| action.clone())
        })
        .collect();
    changed.then_some(out)
}

/// `query` with each `label:` term that names `from`, whatever its case, naming `to` instead.
/// Every other word stays as it was typed.
pub fn query_relabelled(query: &str, from: &str, to: &str) -> Option<String> {
    let mut changed = false;
    let mut out = String::new();
    let mut term = String::new();
    let mut quoted = false;
    let mut finish = |term: &mut String, out: &mut String| {
        let (not, rest) = match term.strip_prefix('-') {
            Some(rest) => ("-", rest),
            None => ("", term.as_str()),
        };
        let named = rest
            .split_once(':')
            .filter(|(field, _)| field.eq_ignore_ascii_case("label"))
            .filter(|(_, value)| value.replace('"', "").to_lowercase() == from.to_lowercase());
        match named {
            Some((field, _)) => {
                let quote = if to.contains(char::is_whitespace) {
                    "\""
                } else {
                    ""
                };
                out.push_str(&format!("{not}{field}:{quote}{to}{quote}"));
                changed = true;
            }
            None => out.push_str(term),
        }
        term.clear();
    };
    for c in query.chars() {
        if c.is_whitespace() && !quoted {
            finish(&mut term, &mut out);
            out.push(c);
        } else {
            quoted ^= c == '"';
            term.push(c);
        }
    }
    finish(&mut term, &mut out);
    changed.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::id::account_id_from_uuid;

    fn account(n: u128) -> AccountId {
        account_id_from_uuid(uuid::Uuid::from_u128(n))
    }

    #[test]
    fn a_label_term_is_renamed_and_nothing_else_is() {
        let cases = [
            ("label:travel", "travel", "trips", Some("label:trips")),
            (
                "from:ada  -label:Travel x",
                "travel",
                "Big Trips",
                Some("from:ada  -label:\"Big Trips\" x"),
            ),
            (
                "label:\"my travel\" is:unread",
                "My Travel",
                "trips",
                Some("label:trips is:unread"),
            ),
            ("label:travels travel", "travel", "trips", None),
            ("\"label:travel\"", "travel", "trips", None),
        ];
        for (query, from, to, want) in cases {
            assert_eq!(
                query_relabelled(query, from, to).as_deref(),
                want,
                "{query}"
            );
        }
    }

    #[test]
    fn only_the_moved_folder_of_its_account_is_rewritten() {
        let folder = |n, path: &str| {
            Filter::InFolder(MailboxRef {
                account: account(n),
                path: path.to_owned(),
            })
        };
        let renamed = |path: &str| mail_domain::folder::renamed(path, "a", "b/a", Some('/'));
        let filter = Filter::And(vec![folder(1, "a/x"), folder(2, "a"), Filter::All]);
        assert_eq!(
            filter_moved(&filter, &account(1), &renamed),
            Some(Filter::And(vec![
                folder(1, "b/a/x"),
                folder(2, "a"),
                Filter::All
            ]))
        );
        assert_eq!(filter_moved(&folder(1, "ab"), &account(1), &renamed), None);
        let actions = [RuleAction::File("a".to_owned()), RuleAction::Star];
        assert_eq!(
            actions_renamed(&actions, &|_| None, &renamed),
            Some(vec![RuleAction::File("b/a".to_owned()), RuleAction::Star])
        );
        assert_eq!(actions_renamed(&actions[1..], &|_| None, &renamed), None);
    }
}
