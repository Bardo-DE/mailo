-- What the person said of a sender by calling their mail spam or not spam, a row a message. A
-- sender whose latest row is 'ham' is never judged junk. It names no row of `message`: what was
-- said outlives the mail it was said of.
CREATE TABLE junk_sender (
  id      INTEGER PRIMARY KEY,  -- the order it was said in
  message BLOB NOT NULL UNIQUE CHECK (length(message) = 16),
  address TEXT NOT NULL,        -- lower case
  verdict TEXT NOT NULL CHECK (verdict IN ('spam','ham'))
) STRICT;
CREATE INDEX junk_sender_address ON junk_sender(address, id);

-- Mail the junk filter itself called junk, which it does not then learn from.
CREATE TABLE junk_judged (
  message BLOB PRIMARY KEY CHECK (length(message) = 16) REFERENCES message(id) ON DELETE CASCADE
) STRICT;
