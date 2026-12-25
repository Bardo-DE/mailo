-- A draft a fetch put in another's place, so a page open on the old one can go over to the new.
CREATE TABLE draft_successor (
  old BLOB PRIMARY KEY CHECK (length(old) = 16),
  new BLOB NOT NULL CHECK (length(new) = 16)
) STRICT;

-- The copies in a server's Drafts folder that could not be read as drafts and are left there.
CREATE TABLE draft_refused (
  account TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  remote  TEXT NOT NULL,                              -- JSON RemoteRef, opaque
  version TEXT,                                       -- which writing, where changed in place
  -- What it waits for before it is read again: the message it answers, or an identity it is
  -- from, told by the hash of the identities there were. Neither: it is not read again.
  waits_message    TEXT,
  waits_identities BLOB CHECK (waits_identities IS NULL OR length(waits_identities) = 32),
  CHECK (waits_message IS NULL OR waits_identities IS NULL),
  PRIMARY KEY (account, remote)
) STRICT;
