//! A junk filter of this client's own, as Mail has: it learns from what the user calls spam and
//! not spam, and judges new mail in the inbox by the words it has learned.
//!
//! Three questions, kept apart, as notifications keep theirs:
//!
//! - **What a message's words say** is [`score`]: Robinson's way of combining each word's
//!   spamminess (Fisher's method over the fifteen words that say most), a pure function of the
//!   counts. Nothing is said until the filter has learned [`ENOUGH`] of each kind.
//! - **Whether it is judged at all** is [`spared`]: never mail from a sender the user has called
//!   Not Spam, nor, as Mail spares them, mail from someone in Contacts, someone the user has
//!   written to, or mail addressed to the user's full name.
//! - **What is done** is the [`Policy`]'s: moved to Spam, or left where it is with a Junk label.
//!   The server's own word (`X-Spam-Flag: YES`, `X-Spam-Status: Yes`) counts as spam when the
//!   policy trusts it, and mail the server filed in its own Junk is learned from, not judged.
//!
//! The counts are kept per account by the store, and reading the contacts that [`spared`] asks
//! about, learning, and acting on a verdict are `mail_core::junk`'s.

use mail_domain::{Body, Judged, JunkCounts, Message};
use std::collections::BTreeSet;

/// Whether the filter judges new mail at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filtering {
    On,
    /// A handle nobody has set the junk filter on does not judge: the settings loader says `On`
    /// when the person's settings do.
    #[default]
    Off,
}

/// What is done with mail judged junk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Treat {
    /// Into Spam, as the user's own Spam would put it.
    #[default]
    Move,
    /// Left where it is, with the [`JUNK_LABEL`] on it.
    Mark,
}

/// Whether one of the reasons to spare a sender, or to trust the server, applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Heed {
    #[default]
    Yes,
    No,
}

/// When the filter runs against the user's rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Order {
    /// After them: a rule that files a message has the last word over it.
    AfterRules,
    /// Before them: junk is out of the inbox before any rule sees it, so a rule that answers or
    /// forwards never speaks for mail the filter has called junk.
    #[default]
    BeforeRules,
}

/// How the filter behaves: Settings' Junk Mail section, as mail-app hands it over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Policy {
    pub filtering: Filtering,
    pub treat: Treat,
    /// Spare a sender in Contacts.
    pub contacts: Heed,
    /// Spare a sender the user has written to.
    pub written_to: Heed,
    /// Spare mail addressed to the user's full name.
    pub full_name: Heed,
    /// Take the server's `X-Spam-Flag` and `X-Spam-Status` as its verdict.
    pub server_says: Heed,
    pub order: Order,
}

/// The label a [`Treat::Mark`] puts on junk.
pub const JUNK_LABEL: &str = "Junk";

/// Messages of each kind the filter must have learned before it judges anything: until then
/// its counts are an accident of the first few messages. SpamBayes and Thunderbird ask for one of
/// each and SpamAssassin for 200; here a wrong verdict hides wanted mail, and a person's Spam
/// folder gathers thirty in weeks and not two hundred.
pub const ENOUGH: u64 = 30;

/// How sure the filter must be before it calls a message junk.
pub const THRESHOLD: f64 = 0.9;

/// How many of a message's words decide: the ones furthest from neutral.
const TELLING: usize = 15;

/// How far from a half a word must lean to have a say, as in SpamBayes and Thunderbird: words
/// both kinds of mail use are noise.
const LEANING: f64 = 0.1;

/// The most words one message teaches or is judged by: a message of a hundred thousand
/// different tokens is not worth more than its first two thousand.
pub const MOST_WORDS: usize = 2000;

/// The distinct words a message is judged by: its sender's domain as one word, then its
/// subject's and its text's, at most [`MOST_WORDS`] of them, the earlier first. A word is a run
/// of three to twenty letters or digits, folded to lower case. Chinese, Japanese, Korean and
/// Thai are not cut into such words, so a run of them gives each pair of neighbouring characters.
pub fn words(message: &Message) -> Vec<String> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out: Vec<String> = Vec::new();
    // Whether there is room for no more.
    let mut add = |word: String| {
        if out.len() < MOST_WORDS && seen.insert(word.clone()) {
            out.push(word);
        }
        out.len() >= MOST_WORDS
    };
    if let Some(from) = &message.from {
        add(format!("from:{}", from.email.domain()));
    }
    let text = match &message.body {
        Body::Present { text, .. } => text.as_deref().unwrap_or(""),
        Body::Absent => "",
    };
    for source in [message.subject.as_str(), text] {
        for run in source.split(|c: char| !c.is_alphanumeric() && !unspaced(c)) {
            let chars: Vec<char> = run.chars().collect();
            for part in chars.chunk_by(|a, b| unspaced(*a) == unspaced(*b)) {
                if part.first().is_some_and(|c| unspaced(*c)) {
                    for pair in part.windows(2) {
                        if add(pair.iter().collect()) {
                            return out;
                        }
                    }
                } else if (3..=20).contains(&part.len())
                    && !part.iter().all(char::is_ascii_digit)
                    && add(part.iter().collect::<String>().to_lowercase())
                {
                    return out;
                }
            }
        }
    }
    out
}

/// Whether `c` is of a script whose words are too short or too run together to be found between
/// spaces: CJK ideographs, kana, Hangul and Thai.
fn unspaced(c: char) -> bool {
    matches!(c,
        '\u{0e01}'..='\u{0e3a}'      // Thai, without its currency sign
        | '\u{0e40}'..='\u{0e4e}'
        | '\u{1100}'..='\u{11ff}'    // Hangul Jamo
        | '\u{3005}'                 // the ideograph repeat mark
        | '\u{3041}'..='\u{309f}'    // Hiragana
        | '\u{30a1}'..='\u{30fa}'    // Katakana, without its middle dot
        | '\u{30fc}'..='\u{30ff}'
        | '\u{3131}'..='\u{318e}'    // Hangul compatibility Jamo
        | '\u{3400}'..='\u{4dbf}'    // CJK ideographs
        | '\u{4e00}'..='\u{9fff}'
        | '\u{ac00}'..='\u{d7a3}'    // Hangul syllables
        | '\u{f900}'..='\u{faff}'
        | '\u{ff66}'..='\u{ff9f}'    // half-width Katakana
        | '\u{20000}'..='\u{3ffff}')
}

/// How likely a message is junk, from `counts` of the words it has: near 1 junk, near 0 not, 0.5
/// when the words say nothing. `None` until the filter has learned [`ENOUGH`] of each kind.
pub fn score(counts: &JunkCounts) -> Option<f64> {
    if counts.spam < ENOUGH || counts.ham < ENOUGH {
        return None;
    }
    let (spams, hams) = (counts.spam as f64, counts.ham as f64);
    // Robinson's f(w): the word's own spamminess, pulled towards a half by how little it has
    // been seen.
    let mut each: Vec<f64> = counts
        .words
        .iter()
        .map(|(_, spam, ham)| {
            let (b, g) = (*spam as f64 / spams, *ham as f64 / hams);
            let seen = (*spam + *ham) as f64;
            let p = if b + g == 0.0 { 0.5 } else { b / (b + g) };
            ((0.5 + seen * p) / (1.0 + seen)).clamp(0.01, 0.99)
        })
        .filter(|f: &f64| (f - 0.5).abs() >= LEANING)
        .collect();
    if each.is_empty() {
        return Some(0.5);
    }
    each.sort_by(|a, b| (b - 0.5).abs().total_cmp(&(a - 0.5).abs()));
    each.truncate(TELLING);
    let n = each.len();
    let h = chi_squared_survival(-2.0 * each.iter().map(|f| f.ln()).sum::<f64>(), 2 * n);
    let s = chi_squared_survival(
        -2.0 * each.iter().map(|f| (1.0 - f).ln()).sum::<f64>(),
        2 * n,
    );
    Some((1.0 + h - s) / 2.0)
}

/// The probability a chi-squared variable with `freedom` (even) degrees exceeds `x`.
fn chi_squared_survival(x: f64, freedom: usize) -> f64 {
    let m = x / 2.0;
    let mut term = (-m).exp();
    let mut sum = term;
    for i in 1..freedom / 2 {
        term *= m / i as f64;
        sum += term;
    }
    sum.min(1.0)
}

/// What the user's own records say of a sender: whether they are in Contacts (by the user's
/// hand or an address book's, not just by having written), whether the user has written to them,
/// and whether the last the user said of their mail was Not Spam.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Acquaintance {
    pub called_not_spam: bool,
    pub in_contacts: bool,
    pub written_to: bool,
}

/// Whether `message` is spared judging, by whom it is from or to: `from` is what the records
/// say of its sender, `names` are the user's full names, from their identities.
pub fn spared(from: Acquaintance, message: &Message, policy: &Policy, names: &[String]) -> bool {
    // The user's own word about this sender: no setting sets it aside.
    if from.called_not_spam {
        return true;
    }
    if policy.contacts == Heed::Yes && from.in_contacts {
        return true;
    }
    if policy.written_to == Heed::Yes && from.written_to {
        return true;
    }
    policy.full_name == Heed::Yes
        && message.to.iter().chain(&message.cc).any(|to| {
            to.name.as_deref().is_some_and(|name| {
                names
                    .iter()
                    .any(|mine| mine.eq_ignore_ascii_case(name.trim()))
            })
        })
}

/// Whether the server that delivered `raw` said it is spam.
pub fn server_says_spam(raw: &[u8]) -> bool {
    let flag = mail_domain::archive::header(raw, "X-Spam-Flag")
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("yes"));
    let status = mail_domain::archive::header(raw, "X-Spam-Status").is_some_and(|value| {
        value
            .trim()
            .split([',', ' ', ';'])
            .next()
            .is_some_and(|first| first.eq_ignore_ascii_case("yes"))
    });
    flag || status
}

/// What learning a message as `judged` does, given what it was learned as before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Learned {
    /// It was not learned before.
    New,
    /// It was learned as this already: nothing changes.
    Unchanged,
    /// It was learned the other way, which is taken back first.
    Turned,
}

/// What learning a message as `judged` does, given `prior`: what it was learned as, if it was.
pub fn learning(prior: Option<Judged>, judged: Judged) -> Learned {
    match prior {
        None => Learned::New,
        Some(prior) if prior == judged => Learned::Unchanged,
        Some(_) => Learned::Turned,
    }
}

/// The verdict a message learned as `judged` takes back when it turns.
pub fn opposite(judged: Judged) -> Judged {
    match judged {
        Judged::Spam => Judged::Ham,
        Judged::Ham => Judged::Spam,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::testing::message;

    #[test]
    fn a_messages_words_are_its_subjects_its_texts_and_its_senders_domain() {
        let words = words(&message(
            1,
            "Promo@Prizes.Example",
            "FREE prize!!",
            "a free 2026 lottery",
        ));
        assert_eq!(words, ["from:prizes.example", "free", "prize", "lottery"]);
    }

    #[test]
    fn unspaced_scripts_give_pairs_of_characters_and_the_other_words_stay_as_they_were() {
        let cases: &[(&str, &[&str])] = &[
            ("中獎通知", &["中獎", "獎通", "通知"]),
            ("おめでとう", &["おめ", "めで", "でと", "とう"]),
            ("당첨 안내", &["당첨", "안내"]),
            ("รางวัล", &["รา", "าง", "งว", "วั", "ัล"]),
            ("Q3報告書 ready", &["報告", "告書", "ready"]),
            ("中、獎", &[]),
            ("Résumé 2026 of ab", &["résumé"]),
        ];
        for (subject, want) in cases {
            let mut message = message(1, "a@x.example", subject, "");
            message.from = None;
            assert_eq!(words(&message), *want, "{subject}");
        }
    }

    /// A filter that has only just begun, with as much of each kind, calls none of the ordinary
    /// mail junk, though it shares words with the junk.
    #[test]
    fn a_small_even_corpus_does_not_call_ordinary_mail_junk() {
        let spam: Vec<Vec<String>> = (0..ENOUGH)
            .map(|n| {
                let text = format!(
                    "hello your account claim the free prize winner today offer{n} please click"
                );
                words(&message(1, "promo@prizes.example", "You won", &text))
            })
            .collect();
        let topics = ["budget", "lunch", "invoice", "school", "garden", "flight"];
        let ham: Vec<Vec<String>> = (0..ENOUGH as usize)
            .map(|n| {
                let topic = topics[n % topics.len()];
                let text = format!(
                    "hello about the {topic} tomorrow, please tell your team today note{n} thanks"
                );
                words(&message(1, "bob@work.example", topic, &text))
            })
            .collect();
        let judged = |subject: &str, text: &str| {
            let of = words(&message(1, "carol@friends.example", subject, text));
            let held = |corpus: &[Vec<String>], word: &String| {
                corpus.iter().filter(|m| m.contains(word)).count() as u64
            };
            score(&JunkCounts {
                spam: ENOUGH,
                ham: ENOUGH,
                words: of
                    .iter()
                    .map(|w| (w.clone(), held(&spam, w), held(&ham, w)))
                    .filter(|(_, s, h)| s + h > 0)
                    .collect(),
            })
            .unwrap()
        };
        let ordinary = [
            ("Dinner", "hello, are you free today? please tell me"),
            (
                "Your account",
                "please click the invoice and tell your team today",
            ),
            ("Flight", "about the flight tomorrow, thanks"),
            ("Nothing known", "zebras quietly juggle marmalade"),
        ];
        for (subject, text) in ordinary {
            let p = judged(subject, text);
            assert!(p < THRESHOLD, "{subject}: {p}");
        }
        let p = judged("You won", "claim the free prize winner, click");
        assert!(p >= THRESHOLD, "junk is still told: {p}");
    }

    #[test]
    fn the_score_says_nothing_until_enough_is_learned_and_then_leans_the_right_way() {
        let counts = |spam, ham, words: Vec<(&str, u64, u64)>| JunkCounts {
            spam,
            ham,
            words: words
                .into_iter()
                .map(|(w, s, h)| (w.to_owned(), s, h))
                .collect(),
        };
        assert_eq!(
            score(&counts(ENOUGH - 1, ENOUGH, vec![("prize", ENOUGH - 1, 0)])),
            None,
            "too little spam"
        );
        assert_eq!(
            score(&counts(ENOUGH, ENOUGH, vec![])),
            Some(0.5),
            "no word it knows"
        );
        let spammy = score(&counts(
            ENOUGH,
            ENOUGH,
            vec![("prize", ENOUGH - 1, 0), ("winner", ENOUGH - 2, 1)],
        ))
        .unwrap();
        let hammy = score(&counts(
            ENOUGH,
            ENOUGH,
            vec![("budget", 0, ENOUGH - 1), ("meeting", 1, ENOUGH - 2)],
        ))
        .unwrap();
        assert!(spammy > THRESHOLD, "{spammy}");
        assert!(hammy < 0.1, "{hammy}");
    }

    #[test]
    fn the_servers_verdict_is_read_from_its_headers() {
        let cases: &[(&[u8], bool)] = &[
            (b"X-Spam-Flag: YES\r\nSubject: hi\r\n\r\nbody", true),
            (b"X-Spam-Status: Yes, score=9.1\r\n\r\n", true),
            (b"X-Spam-Status: No, score=0.1\r\n\r\n", false),
            (b"Subject: hi\r\n\r\nX-Spam-Flag: YES", false),
            (b"", false),
        ];
        for (raw, want) in cases {
            assert_eq!(
                server_says_spam(raw),
                *want,
                "{}",
                String::from_utf8_lossy(raw)
            );
        }
    }

    #[test]
    fn a_message_of_a_hundred_thousand_words_is_judged_by_its_first_two_thousand() {
        let text: String = (0..100_000).map(|n| format!("w{n:06} ")).collect();
        let big = message(1, "promo@prizes.example", "Subject words", &text);
        let words = words(&big);
        assert_eq!(words.len(), MOST_WORDS);
        assert_eq!(words[0], "from:prizes.example");
        assert_eq!(&words[1..3], ["subject", "words"]);
        assert_eq!(words[3], "w000000");
    }
}
