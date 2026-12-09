//! A message read back as a mail program would: what the tests need of one, over `mail-parser`.

use jiff::Timestamp;
use mail_parser::{MessageParser, PartType};

/// What a test reads of a message.
pub struct Read {
    pub subject: String,
    pub text: Option<String>,
    pub to: Vec<String>,
    pub attachments: usize,
    pub date: Option<Timestamp>,
}

/// `raw` read; `None` for bytes that are not a message.
pub fn parse(raw: &[u8]) -> Option<Read> {
    let message = MessageParser::default().parse(raw)?;
    Some(Read {
        subject: message.subject().unwrap_or_default().to_owned(),
        text: message.text_bodies().find_map(|part| match &part.body {
            PartType::Text(text) => Some(text.to_string()),
            _ => None,
        }),
        to: message
            .to()
            .map(|list| {
                list.iter()
                    .filter_map(|addr| addr.address().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
        attachments: message
            .attachments()
            .filter(|part| !matches!(part.body, PartType::Multipart(_)))
            .count(),
        date: message
            .date()
            .and_then(|date| Timestamp::from_second(date.to_timestamp()).ok()),
    })
}
