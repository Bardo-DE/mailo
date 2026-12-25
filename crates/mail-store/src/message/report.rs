//! Which messages are reported as phishing: the table `phishing_report`.

use mail_domain::{MessageId, Report};

use crate::codec;
use crate::transaction::sealed::Sealed;
use crate::{Reads, StoreError, Write};

const REPORT: &str = include_str!("../../sql/message/phishing_report.sql");
const WITHDRAW: &str = include_str!("../../sql/message/phishing_withdraw.sql");
const REPORTED: &str = include_str!("../../sql/message/phishing_reported.sql");

/// Keeps or forgets the report of `id`. A message that is gone has nothing to report.
pub async fn set_report(
    write: &mut Write,
    id: MessageId,
    report: Report,
) -> Result<(), StoreError> {
    let statement = match report {
        Report::Phishing => REPORT,
        Report::Withdrawn => WITHDRAW,
    };
    let done = sqlx::query(statement)
        .bind(codec::id_blob(id.as_uuid()))
        .execute(write.connection())
        .await?;
    if done.rows_affected() > 0
        && let Some(thread) = super::thread_of(write, id).await?
    {
        write.touch_thread(thread);
    }
    Ok(())
}

/// Those of `ids` that are reported as phishing.
pub async fn reported(
    reads: &mut impl Reads,
    ids: &[MessageId],
) -> Result<Vec<MessageId>, StoreError> {
    let mut reported = Vec::new();
    for id in ids {
        let row = sqlx::query(REPORTED)
            .bind(codec::id_blob(id.as_uuid()))
            .fetch_optional(reads.connection())
            .await?;
        if row.is_some() {
            reported.push(*id);
        }
    }
    Ok(reported)
}
