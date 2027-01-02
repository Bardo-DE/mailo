-- When the person took an address out of the recipient suggestions. It is not suggested again
-- until they write to it after that.
ALTER TABLE contact ADD COLUMN dismissed_at INTEGER;

-- A card made here for a synced address book, which its server does not have yet: the next sync
-- of the book creates it.
ALTER TABLE card ADD COLUMN unsent INTEGER NOT NULL DEFAULT 0 CHECK (unsent IN (0,1));

-- A card deleted here that its server still has: the next sync of its book deletes it there, and
-- until then the server's listing does not bring it back.
CREATE TABLE card_gone (
  href TEXT PRIMARY KEY,
  book TEXT NOT NULL REFERENCES address_book(url) ON DELETE CASCADE,
  name TEXT NOT NULL,
  etag TEXT,
  -- The card it was merged into: it is deleted on the server only once that card is there with
  -- what this one said.
  into_card TEXT
) STRICT;
CREATE INDEX card_gone_book ON card_gone(book);
