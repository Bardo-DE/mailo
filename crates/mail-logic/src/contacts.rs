//! What importing a file of contacts did, as a value (reading a `.vcf` file and writing what it
//! holds are `mail_core::contacts`'s), how a CSV export of another address book is read
//! ([`spreadsheet`]), and how cards of one person are made one ([`merge`]).

pub mod merge;
pub mod spreadsheet;

/// What importing a file of contacts did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Imported {
    /// Cards in the file.
    pub cards: usize,
    /// Addresses added to the book.
    pub addresses: usize,
    /// Cards of kind group, each now a group of this book.
    pub groups: usize,
    /// Cards of people, each now a card of this book.
    pub people: usize,
    /// Cards that are not groups and carried no email address: kept, but nothing to write to.
    pub empty: usize,
    /// Cards of people that were not in the book before.
    pub added: usize,
    /// Cards imported before that the file says something else about now, replaced.
    pub updated: usize,
    /// Cards and rows left out: in the book already, saying neither a name nor an address, or
    /// not readable.
    pub skipped: usize,
}
