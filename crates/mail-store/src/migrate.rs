//! The schema's versions: numbered SQL files, applied in order, each in its own transaction.
//! `PRAGMA user_version` says how many have run.

use sqlx::{Connection, SqlitePool};

use crate::StoreError;

/// Every migration, in order; the n-th brings the schema to version n.
pub(crate) const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_baseline.sql"),
    include_str!("../migrations/0002_search_terms.sql"),
    include_str!("../migrations/0003_message_order.sql"),
    include_str!("../migrations/0004_blob_cut.sql"),
    include_str!("../migrations/0005_reply_marks.sql"),
    include_str!("../migrations/0006_contact_sync.sql"),
    include_str!("../migrations/0007_phishing_report.sql"),
    include_str!("../migrations/0008_attachment_text.sql"),
    include_str!("../migrations/0009_draft_copy.sql"),
    include_str!("../migrations/0010_draft_follow.sql"),
    include_str!("../migrations/0011_not_done.sql"),
    include_str!("../migrations/0012_unjudged.sql"),
    include_str!("../migrations/0013_draft_doubt.sql"),
    include_str!("../migrations/0014_mailing_list.sql"),
    include_str!("../migrations/0015_outbox_begun.sql"),
    include_str!("../migrations/0016_vacation_off.sql"),
    include_str!("../migrations/0017_relisting.sql"),
    include_str!("../migrations/0018_said.sql"),
    include_str!("../migrations/0019_server_owed.sql"),
    include_str!("../migrations/0020_reread.sql"),
    include_str!("../migrations/0021_stubs.sql"),
    include_str!("../migrations/0022_draft_original.sql"),
    include_str!("../migrations/0023_message_heard.sql"),
    include_str!("../migrations/0024_junk_senders.sql"),
    include_str!("../migrations/0025_said_back.sql"),
    include_str!("../migrations/0026_contact_outgoing.sql"),
    include_str!("../migrations/0027_blocked_senders.sql"),
];

/// The schema version this build writes.
pub(crate) const LATEST: u32 = MIGRATIONS.len() as u32;

/// Brings the database to [`LATEST`]. A database from a newer build is refused, not touched.
pub(crate) async fn run(writer: &SqlitePool) -> Result<(), StoreError> {
    let mut connection = writer.acquire().await?;
    let current = known(version(&mut connection).await?)?;
    for (version, sql) in (1..).zip(MIGRATIONS.iter().copied()).skip(current as usize) {
        // A full disk or a damaged file is said as that, not as the migration's own fault.
        let failed = |error: sqlx::Error| match StoreError::from(error) {
            why @ (StoreError::Full | StoreError::Damaged(_)) => why,
            why => StoreError::Migration {
                version,
                why: why.to_string(),
            },
        };
        let mut transaction = connection
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(failed)?;
        // Read again now that no one else can write: another process opening the same database
        // may have run this one since.
        if known(self::version(&mut transaction).await?)? >= version {
            continue;
        }
        sqlx::raw_sql(sql)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        // A pragma takes no parameters; the value is a number this module made.
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "PRAGMA user_version = {version}"
        )))
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
    }
    Ok(())
}

/// `found`, unless a newer build wrote it.
fn known(found: u32) -> Result<u32, StoreError> {
    if found > LATEST {
        return Err(StoreError::TooNew {
            found,
            latest: LATEST,
        });
    }
    Ok(found)
}

async fn version(connection: &mut sqlx::SqliteConnection) -> Result<u32, StoreError> {
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(connection)
        .await?;
    u32::try_from(version).map_err(|_| StoreError::Migration {
        version: 0,
        why: format!("user_version {version} is not a schema version"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode};
    use std::time::Duration;

    /// Two processes opening one database at an upgrade both read the old version before either
    /// may write. The second runs no migration twice.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn two_that_open_one_database_at_once_both_open_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mail.db");
        let options = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal);
        let mut holder = sqlx::SqliteConnection::connect_with(&options)
            .await
            .unwrap();
        // Holds both at `BEGIN IMMEDIATE`, each having read the version.
        let held = holder.begin_with("BEGIN IMMEDIATE").await.unwrap();
        let open = || {
            let path = path.clone();
            tokio::spawn(async move { crate::Store::open(&path).await.map(drop) })
        };
        let (one, two) = (open(), open());
        tokio::time::sleep(Duration::from_millis(500)).await;
        held.commit().await.unwrap();
        one.await.unwrap().unwrap();
        two.await.unwrap().unwrap();
    }
}
