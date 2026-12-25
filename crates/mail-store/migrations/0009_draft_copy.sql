-- The copies of drafts in a server's Drafts folder, one row each. A draft being replaced there has
-- two for a moment. A row outlives its draft: the copy of one sent or discarded is still to go, and
-- must not be taken for a new draft until it has.
CREATE TABLE draft_copy (
  id         INTEGER PRIMARY KEY,
  account    TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  draft      BLOB NOT NULL CHECK (length(draft) = 16),
  remote     TEXT,                       -- JSON RemoteRef, opaque; none until the server says
  version    TEXT,                       -- which writing, where a draft is changed in place
  message_id TEXT NOT NULL,
  put        BLOB CHECK (length(put) = 32),        -- hash of the bytes put up from here, if any were
  agreed     BLOB NOT NULL CHECK (length(agreed) = 32),  -- hash of what the draft said then
  wanted     TEXT NOT NULL CHECK (wanted IN ('kept','removed')),
  CHECK (remote IS NOT NULL OR version IS NULL)
) STRICT;
CREATE INDEX draft_copy_account ON draft_copy(account);
CREATE INDEX draft_copy_draft ON draft_copy(draft);
