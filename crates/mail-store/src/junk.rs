//! The junk filter's memory: the tables `junk_word`, `junk_total`, `junk_learned` and
//! `junk_learned_word`. They count, per account, how many learned messages held each word, and
//! remember what each message taught so that changing one's mind subtracts exactly that. What
//! the counts mean is `mail_logic::junk`'s. Beside them, `junk_sender` holds what the person
//! said of senders, and `junk_judged` which messages the filter itself called junk.

use std::collections::{BTreeSet, HashMap};

use mail_domain::{AccountId, Judged, JunkCounts, MessageId};
use mail_logic::junk::{Learned, learning, opposite};
use sqlx::{QueryBuilder, Row, Sqlite};

use crate::codec::{self, Word, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Reads, StoreError, Write};

#[cfg(test)]
mod tests;

const LEARNED_VERDICT: &str = include_str!("../sql/junk/learned_verdict.sql");
const LEARNED_PUT: &str = include_str!("../sql/junk/learned_put.sql");
const LEARNED_DELETE: &str = include_str!("../sql/junk/learned_delete.sql");
const LEARNED_WORDS_CLEAR: &str = include_str!("../sql/junk/learned_words_clear.sql");
const TAKE_BACK_WORDS: &str = include_str!("../sql/junk/take_back_words.sql");
const TAKE_BACK_TOTAL: &str = include_str!("../sql/junk/take_back_total.sql");
const COUNT_WORDS: &str = include_str!("../sql/junk/count_words.sql");
const COUNT_TOTAL: &str = include_str!("../sql/junk/count_total.sql");
const TOTALS: &str = include_str!("../sql/junk/totals.sql");
const UNLEARNED_SPAM: &str = include_str!("../sql/junk/unlearned_spam.sql");
const UNLEARNED_WANTED: &str = include_str!("../sql/junk/unlearned_wanted.sql");
const SENDER_PUT: &str = include_str!("../sql/junk/sender_put.sql");
const SENDER_FORGET: &str = include_str!("../sql/junk/sender_forget.sql");
const SENDER_VERDICT: &str = include_str!("../sql/junk/sender_verdict.sql");
const JUDGED_PUT: &str = include_str!("../sql/junk/judged_put.sql");

/// How many words one statement binds: well under SQLite's limit on variables.
const WORDS_PER_STATEMENT: usize = 400;

/// How many learned messages and how many words each verdict adds or takes back: one of each
/// column.
fn columns(judged: Judged) -> (i64, i64) {
    match judged {
        Judged::Spam => (1, 0),
        Judged::Ham => (0, 1),
    }
}

/// Counts `words`, the words of `message` on `account`, as `judged`. A message already learned so
/// changes nothing; one learned the other way is taken back first, by the words it was learned
/// with and not by `words`. [`StoreError::Conflict`] when there is no such message or account.
pub async fn learn(
    write: &mut Write,
    account: &AccountId,
    message: MessageId,
    words: &[String],
    judged: Judged,
) -> Result<Learned, StoreError> {
    let blob = codec::id_blob(message.as_uuid());
    let prior = sqlx::query(LEARNED_VERDICT)
        .bind(&blob)
        .fetch_optional(write.connection())
        .await?
        .map(|row| {
            Judged::from_word(&row.try_get::<String, _>("verdict")?)
                .map_err(unreadable("junk verdict"))
        })
        .transpose()?;
    let learned = learning(prior, judged);
    if learned == Learned::Unchanged {
        return Ok(learned);
    }
    if prior.is_some() {
        take_back(write, account, &blob, opposite(judged)).await?;
        sqlx::query(LEARNED_WORDS_CLEAR)
            .bind(&blob)
            .execute(write.connection())
            .await?;
    }
    sqlx::query(LEARNED_PUT)
        .bind(&blob)
        .bind(judged.word())
        .execute(write.connection())
        .await?;
    let distinct: BTreeSet<&str> = words.iter().map(String::as_str).collect();
    let distinct: Vec<&str> = distinct.into_iter().collect();
    for chunk in distinct.chunks(WORDS_PER_STATEMENT) {
        let mut insert: QueryBuilder<Sqlite> =
            QueryBuilder::new("INSERT INTO junk_learned_word (message, word) ");
        insert.push_values(chunk, |mut row, word| {
            row.push_bind(&blob).push_bind(*word);
        });
        insert.build().execute(write.connection()).await?;
    }
    let (spam, ham) = columns(judged);
    sqlx::query(COUNT_WORDS)
        .bind(account.as_str())
        .bind(&blob)
        .bind(spam)
        .bind(ham)
        .execute(write.connection())
        .await?;
    sqlx::query(COUNT_TOTAL)
        .bind(account.as_str())
        .bind(spam)
        .bind(ham)
        .execute(write.connection())
        .await?;
    Ok(learned)
}

/// Messages of `account` that teach the filter `judged` by where they are and what was done with
/// them, and have not taught it yet, at most `most`. As spam: what is in Spam, among the newest
/// `newest` there. As wanted, among the account's newest `newest` messages: one in the inbox or
/// Archive that was replied to, forwarded or starred, or one read and archived from a
/// conversation that is not muted. Never one whose body has not come, nor one the filter itself
/// called junk; as spam, none from a sender since called Not Spam.
pub async fn unlearned(
    reads: &mut impl Reads,
    account: &AccountId,
    judged: Judged,
    newest: u32,
    most: u32,
) -> Result<Vec<MessageId>, StoreError> {
    let sql = match judged {
        Judged::Spam => UNLEARNED_SPAM,
        Judged::Ham => UNLEARNED_WANTED,
    };
    sqlx::query(sql)
        .bind(account.as_str())
        .bind(newest)
        .bind(most)
        .fetch_all(reads.connection())
        .await?
        .iter()
        .map(|row| crate::message::message_id(&row.try_get::<Vec<u8>, _>("id")?))
        .collect()
}

/// Keeps that the person said `judged` of the sender of `message`, as the latest word on them. A
/// message that names no sender, or is not there, says nothing.
pub async fn sender_judged(
    write: &mut Write,
    message: MessageId,
    judged: Judged,
) -> Result<(), StoreError> {
    sqlx::query(SENDER_PUT)
        .bind(codec::id_blob(message.as_uuid()))
        .bind(judged.word())
        .execute(write.connection())
        .await?;
    Ok(())
}

/// Whether the latest the person said of the sender at `address` is that their mail is not junk.
pub async fn sender_spared(reads: &mut impl Reads, address: &str) -> Result<bool, StoreError> {
    let said = sqlx::query(SENDER_VERDICT)
        .bind(address.to_ascii_lowercase())
        .fetch_optional(reads.connection())
        .await?
        .map(|row| row.try_get::<String, _>("verdict"))
        .transpose()?;
    Ok(said.as_deref() == Some(Judged::Ham.word()))
}

/// Keeps that the filter itself called `message` junk.
pub async fn judged_here(write: &mut Write, message: MessageId) -> Result<(), StoreError> {
    sqlx::query(JUDGED_PUT)
        .bind(codec::id_blob(message.as_uuid()))
        .execute(write.connection())
        .await?;
    Ok(())
}

/// Takes back what `message` taught `account`'s filter, when it was learned as `judged`: the
/// words it was learned with are subtracted and it counts as not learned. What was said of its
/// sender as `judged` is taken back with it. `false` when it was not learned, or was learned the
/// other way, which is then left as it is.
pub async fn forget(
    write: &mut Write,
    account: &AccountId,
    message: MessageId,
    judged: Judged,
) -> Result<bool, StoreError> {
    let blob = codec::id_blob(message.as_uuid());
    sqlx::query(SENDER_FORGET)
        .bind(&blob)
        .bind(judged.word())
        .execute(write.connection())
        .await?;
    let held = sqlx::query(LEARNED_VERDICT)
        .bind(&blob)
        .fetch_optional(write.connection())
        .await?
        .map(|row| row.try_get::<String, _>("verdict"))
        .transpose()?;
    if held.as_deref() != Some(judged.word()) {
        return Ok(false);
    }
    take_back(write, account, &blob, judged).await?;
    // The words go with the row.
    sqlx::query(LEARNED_DELETE)
        .bind(&blob)
        .execute(write.connection())
        .await?;
    Ok(true)
}

/// What `account`'s filter knows of `words`: its totals, and each of the words it has seen, in
/// the order asked.
pub async fn counts(
    reads: &mut impl Reads,
    account: &AccountId,
    words: &[String],
) -> Result<JunkCounts, StoreError> {
    let (spam, ham) = match sqlx::query(TOTALS)
        .bind(account.as_str())
        .fetch_optional(reads.connection())
        .await?
    {
        Some(row) => (row.try_get("spam")?, row.try_get("ham")?),
        None => (0, 0),
    };
    let mut counted: HashMap<String, (u64, u64)> = HashMap::new();
    for chunk in words.chunks(WORDS_PER_STATEMENT) {
        let mut select: QueryBuilder<Sqlite> =
            QueryBuilder::new("SELECT word, spam, ham FROM junk_word WHERE account = ");
        select.push_bind(account.as_str()).push(" AND word IN (");
        let mut list = select.separated(", ");
        for word in chunk {
            list.push_bind(word);
        }
        list.push_unseparated(")");
        for row in select.build().fetch_all(reads.connection()).await? {
            counted.insert(
                row.try_get("word")?,
                (count(row.try_get("spam")?), count(row.try_get("ham")?)),
            );
        }
    }
    let seen = words
        .iter()
        .filter_map(|word| {
            counted
                .get(word)
                .map(|(spam, ham)| (word.clone(), *spam, *ham))
        })
        .collect();
    Ok(JunkCounts {
        spam: count(spam),
        ham: count(ham),
        words: seen,
    })
}

/// Subtracts one message learned as `judged`, and the words it was learned with, from the counts.
async fn take_back(
    write: &mut Write,
    account: &AccountId,
    message: &[u8],
    judged: Judged,
) -> Result<(), StoreError> {
    let (spam, ham) = columns(judged);
    sqlx::query(TAKE_BACK_WORDS)
        .bind(account.as_str())
        .bind(message)
        .bind(spam)
        .bind(ham)
        .execute(write.connection())
        .await?;
    sqlx::query(TAKE_BACK_TOTAL)
        .bind(account.as_str())
        .bind(spam)
        .bind(ham)
        .execute(write.connection())
        .await?;
    Ok(())
}

/// A stored count as a number.
fn count(stored: i64) -> u64 {
    // The columns never go below nought (a subtraction stops there), so nothing is lost.
    u64::try_from(stored).unwrap_or(0)
}
