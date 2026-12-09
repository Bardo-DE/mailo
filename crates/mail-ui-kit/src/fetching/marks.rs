//! What the sync button shows of the links behind it: a pure mapping from fetch state to the
//! availability the UI kit draws, so it can be tested with a table.

use mail_core::client::fetch::Link;
use ui_components::prelude::Availability;

/// The sync button's availability: busy while any account in view is fetching.
pub fn sync_availability(links: &[&Link]) -> Availability {
    if links.iter().any(|link| link.is_busy()) {
        Availability::Busy
    } else {
        Availability::Enabled
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_core::client::fetch::{First, Live, Step};

    #[test]
    fn the_sync_button_is_busy_while_any_link_runs() {
        let idle = Link::Current {
            at: jiff::civil::date(2026, 10, 1)
                .at(12, 30, 0, 0)
                .to_zoned(jiff::tz::TimeZone::UTC)
                .unwrap()
                .timestamp(),
            live: Live::Polling,
            trouble: vec![],
        };
        let busy = Link::Syncing {
            first: First::No,
            step: Step::Connecting,
            count: None,
            after: Box::new(Link::Fresh),
        };
        assert_eq!(sync_availability(&[]), Availability::Enabled);
        assert_eq!(sync_availability(&[&idle]), Availability::Enabled);
        assert_eq!(sync_availability(&[&idle, &busy]), Availability::Busy);
    }
}
