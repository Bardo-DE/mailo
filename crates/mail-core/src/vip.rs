//! VIPs: the people whose mail matters most, as Mail on the Mac has them.
//!
//! A mark on a person, kept by the store ([`mail_store::contact::put_vip`]) by the address the book
//! keys them by, and one list across every account and Space. A Space's pinned people are that
//! Space's shortcuts and stay so; they are offered as VIPs to mark, not made VIPs by being pinned.
//!
//! What a VIP changes is said here once, for every surface: `is:vip` finds the conversations any
//! of them wrote in ([`Filter::Vip`], which asks the store's list whenever it is run, so a saved
//! view or a rule follows the list), the VIPs place lists them, a row and the reader mark their
//! name, and "Notify for: VIPs only" announces their mail alone
//! ([`mail_logic::notify::Whom`]).

use crate::error::{CoreError, Logged};
use mail_store::{Reads, Write, contact};

pub use mail_store::contact::Vip;

use mail_domain::ParseAddressError;
use mail_logic::contact::learn;
use mail_logic::vip::{Mark, Vips};

/// The VIPs the store holds, or none when it cannot say: a list that cannot be read marks
/// nobody, and is logged.
pub async fn read(reads: &mut impl Reads) -> Vips {
    Vips::new(
        contact::vips(reads)
            .await
            .or_log_default("the VIPs could not be read")
            .iter()
            // Text that is no address names no mailbox: it can match or reach nobody, so it is left out.
            .filter_map(|vip| vip.address.parse().ok()),
    )
}

/// Every VIP, with the name to list each by: the book's, else the one they were marked with,
/// else none.
pub async fn listed(reads: &mut impl Reads) -> Result<Vec<Vip>, CoreError> {
    let vips = contact::vips(reads).await?;
    let mut named = Vec::with_capacity(vips.len());
    for vip in vips {
        let book = contact::get(reads, &vip.address)
            .await
            .or_log("a VIP's contact could not be read")
            .flatten()
            .and_then(|contact| contact.name);
        named.push(Vip {
            name: book.or(vip.name),
            ..vip
        });
    }
    Ok(named)
}

/// Mark `address` a VIP (`name` the name they wrote with, if any) or take the mark off.
pub async fn set(
    write: &mut Write,
    address: &str,
    name: Option<&str>,
    mark: Mark,
) -> Result<(), CoreError> {
    match mark {
        Mark::Vip => {
            // Refused here, by its type: the store's own refusal is worded for the log.
            if learn::normalise(address).is_none() {
                return Err(ParseAddressError::NotAnAddress(address.trim().to_owned()).into());
            }
            contact::put_vip(write, address, name).await?;
        }
        Mark::NotVip => {
            contact::remove_vip(write, address).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_logic::vip::toggled;

    #[tokio::test]
    async fn what_is_no_address_is_refused_by_its_type() {
        let (_dir, store) = mail_store::testing::open().await;
        let mut write = store.write().await.unwrap();
        assert!(matches!(
            set(&mut write, "not an address", None, Mark::Vip).await,
            Err(CoreError::Address(ParseAddressError::NotAnAddress(_)))
        ));
        assert!(read(&mut write).await.is_empty());
    }

    #[tokio::test]
    async fn marking_and_unmarking_goes_through_the_store() {
        let (_dir, store) = mail_store::testing::open().await;
        let mut write = store.write().await.unwrap();
        assert_eq!(toggled(&read(&mut write).await, "dana@x.test"), Mark::Vip);
        set(&mut write, "Dana@X.test", Some("Dana"), Mark::Vip)
            .await
            .unwrap();
        assert_eq!(
            read(&mut write).await,
            Vips::new(["dana@x.test".parse().unwrap()])
        );
        assert_eq!(
            toggled(&read(&mut write).await, "dana@x.test"),
            Mark::NotVip
        );
        contact::put(
            &mut write,
            "dana@x.test",
            Some("Dana W"),
            &contact::Origin::Manual,
        )
        .await
        .unwrap();
        assert_eq!(
            listed(&mut write).await.unwrap(),
            [Vip {
                address: "dana@x.test".to_owned(),
                name: Some("Dana W".to_owned())
            }],
            "the book's name wins"
        );
        set(&mut write, "dana@x.test", None, Mark::NotVip)
            .await
            .unwrap();
        assert!(read(&mut write).await.is_empty());
    }
}
