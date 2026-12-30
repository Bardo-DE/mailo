-- What did not happen says which kind of thing it was. A refused change names the message it was
-- about; a sent copy, a forward and a reply keep the subject, which outlives the message; and
-- messages that could not be read are one row for each folder, with how many.
ALTER TABLE not_done ADD COLUMN kind TEXT NOT NULL DEFAULT 'change'
  CHECK (kind IN ('change','sent_copy','forward','reply','unreadable'));
ALTER TABLE not_done ADD COLUMN subject TEXT;
ALTER TABLE not_done ADD COLUMN folder TEXT;
ALTER TABLE not_done ADD COLUMN count INTEGER NOT NULL DEFAULT 0;
CREATE UNIQUE INDEX not_done_unreadable ON not_done(account, folder) WHERE kind = 'unreadable';

-- Whether an upload is the copy of a message that was sent: refused for good, it is kept here.
ALTER TABLE outbox ADD COLUMN sent_copy INTEGER NOT NULL DEFAULT 0 CHECK (sent_copy IN (0,1));

-- A folder the person picked for a use keeps it while the server does not list it, and the
-- server's own folder of that use plays it meanwhile: one listed folder to a role.
DROP INDEX folder_role;
CREATE UNIQUE INDEX folder_role ON folder(account, role) WHERE role IS NOT NULL AND listed = 1;

-- A rule's forward that waits for attachments the server still has.
CREATE TABLE held_forward (
  id        INTEGER PRIMARY KEY,
  account   TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  message   BLOB REFERENCES message(id) ON DELETE SET NULL,
  recipient TEXT NOT NULL,
  subject   TEXT NOT NULL,
  UNIQUE (message, recipient)
) STRICT;
CREATE INDEX held_forward_account ON held_forward(account);
