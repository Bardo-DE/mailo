-- What was asked of a server and did not happen there, its change here undone. A row stays until
-- the person has read it and puts it away.
CREATE TABLE not_done (
  id      INTEGER PRIMARY KEY,
  account TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  message BLOB REFERENCES message(id) ON DELETE SET NULL,  -- the first it was about, if any
  why     TEXT NOT NULL,
  at      INTEGER NOT NULL
) STRICT;
CREATE INDEX not_done_account ON not_done(account);
CREATE INDEX not_done_message ON not_done(message);
