//! "Block sender" as a decision: which address a conversation's block means, what a block may not
//! cover, and which rules of an account are blocks. The list itself is `mail_store::blocked`, and
//! blocking is `mail_core::rules::block`.

use crate::own::Own;
use jiff::Timestamp;
use mail_domain::{
    AfterMatch, EmailAddress, Filter, Rule, RuleAction, RuleState, SenderPattern, TextMatch,
};

/// What blocking did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocked {
    /// The sender joined the list.
    Made(SenderPattern),
    /// Their mail was blocked already, on every account; nothing was written.
    Already(SenderPattern),
}

/// Whether blocking `pattern` would block one of the person's own addresses.
pub fn covers_own(pattern: &SenderPattern, own: &Own) -> bool {
    own.addresses()
        .iter()
        .any(|mine| pattern.matches(mine.as_str()))
}

/// The entries of `blocked` that act: all but those that cover one of the person's own
/// addresses, as one does once an account is added at a domain that was blocked.
pub fn in_effect(blocked: Vec<SenderPattern>, own: &Own) -> Vec<SenderPattern> {
    blocked
        .into_iter()
        .filter(|pattern| !covers_own(pattern, own))
        .collect()
}

/// Whether `blocked` already says what `pattern` would: it is on the list, or it is one address
/// at a domain that is.
pub fn already(blocked: &[SenderPattern], pattern: &SenderPattern) -> bool {
    blocked.iter().any(|held| {
        held == pattern
            || match pattern {
                SenderPattern::Address(address) => held.matches(address),
                SenderPattern::Domain(_) => false,
            }
    })
}

/// The sender `rule` blocks on its one account, when it is a block and nothing else: enabled, its
/// condition one whole address, its only action Spam, stopping the rules after it. Block Sender
/// made these before the list of blocked senders, and they are on it while they stand.
pub fn rule_block(rule: &Rule) -> Option<SenderPattern> {
    let Filter::From(TextMatch::Exact(address)) = &rule.filter else {
        return None;
    };
    let blocks = rule.state == RuleState::Enabled
        && rule.after == AfterMatch::Stop
        && rule.actions == [RuleAction::Spam];
    // A condition that is no address (an exact display name) blocks no sender.
    let address: EmailAddress = address.parse().ok()?;
    blocks.then(|| SenderPattern::of(&address))
}

/// The address of the newest of `senders` (dated, then the address) that `own` does not include.
pub fn newest_outside(senders: Vec<(Timestamp, EmailAddress)>, own: &Own) -> Option<EmailAddress> {
    senders
        .into_iter()
        .filter(|(_, email)| !own.includes(email))
        .max_by_key(|(date, _)| *date)
        .map(|(_, email)| email)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(hour: i8) -> Timestamp {
        jiff::civil::date(2026, 9, 24)
            .at(hour, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp()
    }

    #[test]
    fn the_newest_sender_who_is_not_the_user_is_the_one_to_block() {
        let own = Own::new([
            "Me@Example.test".parse().unwrap(),
            "alias@example.test".parse().unwrap(),
        ]);
        let senders = vec![
            (at(9), "pest@spam.example".parse().unwrap()),
            (at(11), "ME@example.test".parse().unwrap()),
            (at(10), "other@spam.example".parse().unwrap()),
            (at(12), "alias@example.test".parse().unwrap()),
        ];
        assert_eq!(
            newest_outside(senders, &own),
            Some("other@spam.example".parse().unwrap()),
            "the last word is the user's own, so the newest sender besides them"
        );
    }

    #[test]
    fn a_conversation_the_user_wrote_alone_has_no_one_to_block() {
        let own = Own::new(["me@example.test".parse().unwrap()]);
        let senders = vec![(at(9), "Me@example.test".parse().unwrap())];
        assert_eq!(newest_outside(senders, &own), None);
        assert_eq!(newest_outside(Vec::new(), &own), None);
    }

    fn entry(typed: &str) -> SenderPattern {
        SenderPattern::parse(typed).unwrap()
    }

    #[test]
    fn a_block_over_the_users_own_address_or_domain_does_not_act() {
        let own = Own::new(["me@work.example".parse().unwrap()]);
        let listed = vec![
            entry("me@work.example"),
            entry("@work.example"),
            entry("boss@work.example"),
            entry("@spam.example"),
        ];
        assert_eq!(
            in_effect(listed, &own),
            [entry("boss@work.example"), entry("@spam.example")]
        );
    }

    #[test]
    fn an_address_at_a_blocked_domain_is_blocked_already() {
        let listed = [entry("@spam.example"), entry("pest@shop.example")];
        assert!(already(&listed, &entry("new@spam.example")));
        assert!(already(&listed, &entry("PEST@shop.example")));
        assert!(!already(&listed, &entry("@shop.example")));
        assert!(!already(&listed, &entry("new@notspam.example")));
    }
}
