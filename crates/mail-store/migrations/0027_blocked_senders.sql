-- The senders whose mail goes to Spam, on every account, those added later too: an address, or
-- '@' and a domain, lower case. It names no account and no row of `message`.
CREATE TABLE blocked_sender (
  pattern TEXT PRIMARY KEY,
  made    INTEGER NOT NULL
) STRICT;
