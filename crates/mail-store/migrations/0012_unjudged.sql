-- Mail that has arrived and that the junk filter, the rules and the notices have not seen yet.
-- Written with the mail and taken with what they came to, so none is missed when a pass ends early.
CREATE TABLE unjudged (
  id      INTEGER PRIMARY KEY,  -- the order it arrived in
  message BLOB NOT NULL UNIQUE REFERENCES message(id) ON DELETE CASCADE,
  account TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE
) STRICT;
CREATE INDEX unjudged_account ON unjudged(account);
