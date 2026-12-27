//! What a new rule's page opens with ([`RuleStart`]): nothing, a sender, or one of the rules the
//! list suggests while an account has none. Each is a draft like any other, to be changed or kept.

use mail_core::client::rules::manage::Draft;
use mail_domain::RuleAction;
use mail_domain::address::no_reply_spellings;
use mail_ui_kit::view::{RuleStart, Suggestion};
use mail_ui_model::copy::suggest;
use ui_components::prelude::Icon;

use super::when::{Condition, Field, Joined, Test, query_of};

/// Every suggestion, in the order the list shows them.
pub const ALL: [Suggestion; 4] = [
    Suggestion::Newsletters,
    Suggestion::Person,
    Suggestion::Receipts,
    Suggestion::Notices,
];

/// The element id of the row that opens `rule`, where the keyboard goes back to.
pub fn row_id(rule: Suggestion) -> String {
    let which = match rule {
        Suggestion::Newsletters => "newsletters",
        Suggestion::Person => "person",
        Suggestion::Receipts => "receipts",
        Suggestion::Notices => "notices",
    };
    format!("rules-pane-suggest-{which}")
}

/// What `rule`'s row says, and its glyph.
pub fn face(rule: Suggestion) -> (&'static str, Icon) {
    match rule {
        Suggestion::Newsletters => (suggest::NEWSLETTERS, Icon::FolderInput),
        Suggestion::Person => (suggest::PERSON, Icon::Star),
        Suggestion::Receipts => (suggest::RECEIPTS, Icon::FileText),
        Suggestion::Notices => (suggest::NOTICES, Icon::MailOpen),
    }
}

/// The draft a new rule's page opens on.
pub fn draft(start: &RuleStart) -> Draft {
    let any = |field: Field, values: &[&str]| {
        let rows: Vec<Condition> = values.iter().map(|value| is(field, value)).collect();
        query_of(&rows, Joined::Any)
    };
    match start {
        RuleStart::Blank => Draft::blank(),
        RuleStart::From(email) => Draft {
            name: email.clone(),
            query: any(Field::From, &[email]),
            ..Draft::blank()
        },
        RuleStart::Suggested(Suggestion::Newsletters) => Draft {
            name: suggest::NEWSLETTERS_LABEL.to_owned(),
            query: any(Field::List, &[""]),
            actions: vec![
                RuleAction::Label(suggest::NEWSLETTERS_LABEL.to_owned()),
                RuleAction::Archive,
            ],
            ..Draft::blank()
        },
        RuleStart::Suggested(Suggestion::Person) => Draft {
            actions: vec![RuleAction::Star],
            ..Draft::blank()
        },
        RuleStart::Suggested(Suggestion::Receipts) => Draft {
            name: suggest::RECEIPTS_LABEL.to_owned(),
            query: any(Field::Subject, &suggest::RECEIPT_SUBJECTS),
            actions: vec![RuleAction::Label(suggest::RECEIPTS_LABEL.to_owned())],
            ..Draft::blank()
        },
        RuleStart::Suggested(Suggestion::Notices) => Draft {
            name: suggest::NOTICES_NAME.to_owned(),
            query: {
                let spellings = no_reply_spellings();
                let spellings: Vec<&str> = spellings.iter().map(String::as_str).collect();
                any(Field::From, &spellings)
            },
            actions: vec![RuleAction::MarkRead],
            ..Draft::blank()
        },
    }
}

fn is(field: Field, value: &str) -> Condition {
    Condition {
        field,
        test: Test::Is,
        value: value.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::{ALL, draft};
    use crate::settings::rules::conditions::{self, Writing};
    use crate::settings::rules::work::read_condition;
    use mail_ui_kit::view::{RuleStart, Suggestion};

    /// Every start opens as rows and not as text, and all but the person's, which waits for who,
    /// can be kept as they are.
    #[test]
    fn every_start_opens_as_rows_and_reads_as_a_condition() {
        let starts = ALL
            .into_iter()
            .map(RuleStart::Suggested)
            .chain([RuleStart::From("ada@example.test".to_owned())]);
        for start in starts {
            let draft = draft(&start);
            let (writing, _, rows) = conditions::opened(&draft.query);
            assert_eq!(writing, Writing::Rows, "{start:?}");
            let reads = read_condition(&draft.query, &[], &jiff::tz::TimeZone::UTC).is_ok();
            assert_eq!(
                conditions::ready(writing, &rows, reads),
                start != RuleStart::Suggested(Suggestion::Person),
                "{start:?}: {}",
                draft.query
            );
        }
    }
}
