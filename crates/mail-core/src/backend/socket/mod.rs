//! The servers spoken to over a connection of their own, where a session is a dialogue: the loop
//! that drives one, the connection kept between them,
//! POP3 and SMTP.

pub mod drive;
mod line;
mod pop3;
mod smtp;

pub(crate) use line::Line;
pub(crate) use pop3::Pop3;
pub use pop3::ServerCopies;
pub(crate) use smtp::Smtp;
