//! A message's body: stored here, or still on the server.

use mail_domain::Retry;

/// Whether a message's body can be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    /// Stored. Terminal: a body that is here does not go back to the server.
    Here,
    /// Only the headers are stored.
    Missing,
    /// Being fetched.
    Fetching,
    /// The fetch failed, with what to do about it.
    Failed { retry: Retry, why: String },
}

/// What happened to the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodyEvent {
    /// Someone wants to read it.
    Ask,
    /// It is stored now, however it got here.
    Arrived,
    Failed {
        retry: Retry,
        why: String,
    },
}

/// What the caller must do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyEffect {
    Fetch,
}

impl Body {
    /// What `event` does to the body.
    pub fn step(&self, event: BodyEvent) -> (Body, Option<BodyEffect>) {
        match (self, event) {
            (Body::Here, _) => (Body::Here, None),
            (Body::Missing | Body::Failed { .. }, BodyEvent::Ask) => {
                (Body::Fetching, Some(BodyEffect::Fetch))
            }
            (_, BodyEvent::Arrived) => (Body::Here, None),
            (Body::Fetching, BodyEvent::Failed { retry, why }) => {
                (Body::Failed { retry, why }, None)
            }
            _ => (self.clone(), None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed() -> Body {
        Body::Failed {
            retry: Retry::Now,
            why: "dropped".into(),
        }
    }

    #[test]
    fn every_event_moves_the_body_as_the_table_says() {
        use Body::{Fetching, Here, Missing};
        use BodyEvent::{Arrived, Ask};
        let fails = |retry, why: &str| BodyEvent::Failed {
            retry,
            why: why.into(),
        };
        let fetch = Some(BodyEffect::Fetch);
        let cases = [
            ("ask for a missing body", Missing, Ask, Fetching, fetch),
            ("ask after a failure", failed(), Ask, Fetching, fetch),
            ("asking twice is one fetch", Fetching, Ask, Fetching, None),
            ("here, asked", Here, Ask, Here, None),
            ("here, arrived", Here, Arrived, Here, None),
            ("here, failed", Here, fails(Retry::Now, "x"), Here, None),
            ("arrives unasked", Missing, Arrived, Here, None),
            ("arrives while fetching", Fetching, Arrived, Here, None),
            ("arrives after a failure", failed(), Arrived, Here, None),
            (
                "a failed fetch keeps what to do about it",
                Fetching,
                fails(Retry::NeedsReauth, "no"),
                Body::Failed {
                    retry: Retry::NeedsReauth,
                    why: "no".into(),
                },
                None,
            ),
            (
                "a late failure",
                Missing,
                fails(Retry::Now, "late"),
                Missing,
                None,
            ),
        ];
        for (case, from, event, to, effect) in cases {
            assert_eq!(from.step(event), (to, effect), "{case}");
        }
    }
}
