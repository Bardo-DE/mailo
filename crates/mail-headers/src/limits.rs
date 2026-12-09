/// How much of an untrusted header this crate reads before it stops or refuses.
///
/// The defaults are generous for real mail and cheap to hold against a hostile sender.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Limits {
    /// The most bytes of a message's header block read by [`ListHeaders`](crate::ListHeaders),
    /// [`AuthenticationResults`](crate::AuthenticationResults) and
    /// [`ReceiptRequest`](crate::ReceiptRequest); the rest of the block is not looked at.
    /// Default 1 MiB.
    pub max_headers: usize,
    /// The most URIs one `List-Unsubscribe` or `List-Post` value is read for; the rest are
    /// ignored. Default 32.
    pub max_uris: usize,
    /// The longest URI read, in bytes, for a `mailto:` link or a list URI. A longer one is
    /// refused (a link) or skipped (a list header). Default 16 KiB.
    pub max_uri: usize,
    /// The most recipients, in `to`, `cc` and `bcc` together, one `mailto:` link may name.
    /// Past it the link is refused. Default 100.
    pub max_recipients: usize,
    /// The most `Authentication-Results` fields looked at, topmost first. Default 8.
    pub max_auth_fields: usize,
    /// The most addresses a `Disposition-Notification-To` may name before the message is
    /// treated as asking for no receipt at all: one click must not mail a stranger's list.
    /// Default 4.
    pub max_notify_to: usize,
    /// The most bytes of header fields the charset detector is shown, and of a message the
    /// charset hints are read from. Default 64 KiB.
    pub max_charset_probe: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_headers: 1024 * 1024,
            max_uris: 32,
            max_uri: 16 * 1024,
            max_recipients: 100,
            max_auth_fields: 8,
            max_notify_to: 4,
            max_charset_probe: 64 * 1024,
        }
    }
}
