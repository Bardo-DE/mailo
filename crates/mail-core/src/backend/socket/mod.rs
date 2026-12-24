//! The servers spoken to over a connection of their own, where a session is a dialogue: the loop
//! that drives one, the connection kept between them, and SMTP.

pub mod drive;
mod line;
mod smtp;

pub(crate) use line::Line;
pub(crate) use smtp::Smtp;
