//! VIPs: the people whose mail matters most, marked by hand. A mark on an address, one list
//! across every account. It is not a column of the contact: a VIP can be marked before any mail
//! has taught the book their address, and a contact forgotten and learnt again is still a VIP.

use mail_logic::contact::learn;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write};

const LIST: &str = include_str!("../../sql/contact/vip_list.sql");
const GET: &str = include_str!("../../sql/contact/vip_get.sql");
const UPSERT: &str = include_str!("../../sql/contact/vip_upsert.sql");
const REMOVE: &str = include_str!("../../sql/contact/vip_remove.sql");

/// One VIP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vip {
    /// Lower-cased and trimmed. The key.
    pub address: String,
    /// The name they were marked with, for a list to show when the book has none.
    pub name: Option<String>,
}

/// Every VIP, by address.
pub async fn vips(reads: &mut impl Reads) -> Result<Vec<Vip>, StoreError> {
    let rows = sqlx::query(LIST).fetch_all(reads.connection()).await?;
    rows.iter().map(vip_of).collect()
}

/// Marks an address a VIP, with the name to list them by when the book has none; no name keeps
/// the one they had. Returns the VIP as stored. [`StoreError::Conflict`] for something that is no
/// address.
pub async fn put_vip(
    write: &mut Write,
    address: &str,
    name: Option<&str>,
) -> Result<Vip, StoreError> {
    let normal = learn::normalise(address).ok_or_else(|| StoreError::Conflict {
        why: format!("{address:?} is not an address"),
    })?;
    sqlx::query(UPSERT)
        .bind(&normal)
        .bind(learn::clean_name(name))
        .execute(write.connection())
        .await?;
    let stored = sqlx::query(GET)
        .bind(&normal)
        .fetch_one(write.connection())
        .await?;
    write.touch(Areas::CONTACTS);
    // A list filtered to VIPs changes with the mark.
    write.touch_every_thread();
    vip_of(&stored)
}

/// Takes an address off the VIPs. Whether they were one.
pub async fn remove_vip(write: &mut Write, address: &str) -> Result<bool, StoreError> {
    let Some(address) = learn::normalise(address) else {
        return Ok(false);
    };
    let done = sqlx::query(REMOVE)
        .bind(&address)
        .execute(write.connection())
        .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    write.touch(Areas::CONTACTS);
    write.touch_every_thread();
    Ok(true)
}

fn vip_of(row: &SqliteRow) -> Result<Vip, StoreError> {
    Ok(Vip {
        address: row.try_get("address")?,
        name: row.try_get("name")?,
    })
}
