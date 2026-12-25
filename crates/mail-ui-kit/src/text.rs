use mail_domain::*;
use mail_logic::when::Stamp;

pub fn from_name(message: &Message) -> String {
    message
        .from
        .as_ref()
        .and_then(|from| from.name.clone())
        .unwrap_or_default()
}

/// Where an attachment's bytes are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// Stored in this client's blobs.
    Here,
    /// Still on the server: `Attachment::blob` is `None`.
    OnServer,
    /// Inside a protected message opened for reading: in memory only, never stored.
    Opened,
}

/// One attachment row: its safe name, its size as shown, and where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentRow {
    pub index: usize,
    pub name: String,
    pub size: String,
    pub kept: Kept,
}

/// Each attachment as the reading pane draws it.
///
/// The name is `attach::safe_name`, not the claim: showing `../../escape.pdf` would describe
/// something that does not happen, and the pane and the command must agree.
///
/// While a part is on the server its size is the server's figure before transfer-decoding, and
/// decoding never makes a part larger than its encoded form, so the row says "up to" that
/// figure. That is always true, where an estimate would be a guess.
pub fn attachment_rows(message: &Message) -> Vec<AttachmentRow> {
    message
        .attachments
        .iter()
        .enumerate()
        .map(|(index, a)| {
            let kept = match a.is_here() {
                true => Kept::Here,
                false => Kept::OnServer,
            };
            let size = match kept {
                Kept::Here | Kept::Opened => mail_core::client::attach::human_size(a.size),
                Kept::OnServer => {
                    format!("up to {}", mail_core::client::attach::human_size(a.size))
                }
            };
            AttachmentRow {
                index,
                name: mail_core::client::attach::safe_name(&a.name),
                size,
                kept,
            }
        })
        .collect()
}

/// The sender's address, empty for a message that names none.
pub fn address(message: &Message) -> String {
    message
        .from
        .as_ref()
        .map(|from| from.email.to_string())
        .unwrap_or_default()
}

pub fn stamp(message: &Message, clock: mail_logic::when::HourCycle) -> String {
    mail_logic::when::stamp(
        message.date,
        &jiff::tz::TimeZone::system(),
        Stamp::Full,
        clock,
    )
}

/// Who a conversation's row names: its newest sender, or the words for none.
pub fn sender(summary: &ThreadSummary) -> String {
    summary.from.as_ref().map_or_else(
        || mail_ui_model::copy::empty::NO_SENDER.to_owned(),
        |from| from.shown().to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::{AttachmentRow, Kept, attachment_rows};
    use mail_domain::*;

    /// Where the bytes were put when the message was built.
    ///
    /// Not [`Kept`]: this is the input, and the row's `kept` is what the function decides.
    #[derive(Clone, Copy)]
    enum Stored {
        Held,
        Remote,
    }

    fn carrying(cases: &[(&str, u64, Stored)]) -> Message {
        Message {
            id: MessageId::generate(),
            thread: ThreadId::generate(),
            account: mail_domain::id::new_account_id(),
            key: MessageKey::Rfc(mail_domain::RfcMessageId::parse("rows@example.test").unwrap()),
            date: jiff::Timestamp::from_second(1_700_000_000).unwrap(),
            from: Some(Address {
                name: None,
                email: "sender@example.test".parse().unwrap(),
            }),
            reply_to: Vec::new(),
            to: Vec::new(),
            cc: Vec::new(),
            bcc: Vec::new(),
            subject: "rows".to_owned(),
            in_reply_to: None,
            references: Vec::new(),
            rfc_message_id: mail_domain::RfcMessageId::parse("rows@example.test"),
            read: ReadState::Unread,
            star: Star::Unstarred,
            flag: mail_domain::Hue::Red,
            marks: Default::default(),
            mailbox: MailboxRole::Inbox,
            labels: Vec::new(),
            body: Body::Absent,
            attachments: cases
                .iter()
                .map(|(name, size, stored)| Attachment {
                    name: (*name).to_owned(),
                    mime: mail_domain::media_type::parse("application/octet-stream"),
                    size: *size,
                    content: match stored {
                        Stored::Held => PartContent::Held(BlobHash::of(b"part")),
                        Stored::Remote => PartContent::Remote {
                            section: "2".parse().unwrap(),
                        },
                    },
                    inline: Inline::Attached,
                })
                .collect(),
        }
    }

    #[test]
    fn a_row_names_the_file_says_its_size_and_where_the_bytes_are() {
        // `notes.txt` is already a safe name, so it cannot tell a row that prints the claim
        // from one that prints `safe_name`. `../../etc/passwd` can: the row must show `passwd`.
        const CASES: &[(&str, u64, Stored, &str, &str, Kept)] = &[
            (
                "notes.txt",
                1536,
                Stored::Held,
                "notes.txt",
                "1.5 kB",
                Kept::Here,
            ),
            (
                "report.pdf",
                5 * 1024 * 1024,
                Stored::Remote,
                "report.pdf",
                "up to 5.0 MB",
                Kept::OnServer,
            ),
            (
                "../../etc/passwd",
                512,
                Stored::Held,
                "passwd",
                "512 B",
                Kept::Here,
            ),
        ];

        let inputs: Vec<(&str, u64, Stored)> = CASES
            .iter()
            .map(|(name, size, stored, _, _, _)| (*name, *size, *stored))
            .collect();
        let rows = attachment_rows(&carrying(&inputs));
        assert_eq!(rows.len(), CASES.len(), "one row per attachment");
        for (index, (claim, _, _, expect_name, expect_size, expect_kept)) in
            CASES.iter().enumerate()
        {
            assert_eq!(
                rows[index],
                AttachmentRow {
                    index,
                    name: (*expect_name).to_owned(),
                    size: (*expect_size).to_owned(),
                    kept: *expect_kept,
                },
                "{claim}"
            );
        }
    }
}
