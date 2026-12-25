-- What is kept in step with a contacts server, and how the last try went. An `account` source is
-- an account's provider's own contacts (read only); a `server` source is a CardDAV address, with
-- the account it was added under or none. A source with no account keeps its password in the
-- keyring under its own id.
CREATE TABLE contact_source (
  id           TEXT PRIMARY KEY,
  kind         TEXT NOT NULL CHECK (kind IN ('account','server')),
  account      TEXT REFERENCES account(id) ON DELETE CASCADE,
  url          TEXT,
  login        TEXT,
  enabled      INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0,1)),
  ran_at       INTEGER,
  done_at      INTEGER,
  failure      TEXT,
  why          TEXT,
  failures     INTEGER NOT NULL DEFAULT 0,
  claimed_till INTEGER,
  CHECK ((kind = 'account') = (url IS NULL)),
  CHECK (kind = 'server' OR account IS NOT NULL)
) STRICT;
CREATE UNIQUE INDEX contact_source_account ON contact_source(account) WHERE kind = 'account';

ALTER TABLE address_book ADD COLUMN name TEXT;
ALTER TABLE address_book ADD COLUMN source TEXT REFERENCES contact_source(id) ON DELETE SET NULL;
ALTER TABLE address_book ADD COLUMN read_only INTEGER NOT NULL DEFAULT 0 CHECK (read_only IN (0,1));
CREATE INDEX address_book_source ON address_book(source) WHERE source IS NOT NULL;

-- Books added from the command line are kept in step from now on, each as a server of its own.
INSERT INTO contact_source (id, kind, account, url, login)
SELECT lower(hex(randomblob(16))), 'server', account, url, login
FROM address_book WHERE account IS NOT NULL;
UPDATE address_book
SET source = (SELECT id FROM contact_source WHERE contact_source.url = address_book.url);
