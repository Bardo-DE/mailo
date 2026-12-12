//! The repairs the program makes once, after it opens the store and before anything reads it:
//! each finds what an earlier build left unfinished and finishes it, and finds nothing after.

use crate::CoreError;
use mail_store::Store;

/// OpenPGP keys kept before their dates were recorded have them read from their bytes. How many
/// were dated.
pub async fn date_keys(store: &Store) -> Result<usize, CoreError> {
    Ok(crate::runtime::pgp::date_keys(store).await?)
}
