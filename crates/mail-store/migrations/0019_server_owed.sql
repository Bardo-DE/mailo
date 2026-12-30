-- What is kept here that an account's server has not taken as it stands: its rules, its vacation
-- reply. `change` counts what has changed here and `taken` is the change the server holds, so one
-- is owed while the two differ; one that has taken any has `taken` above zero. `refusal` and `detail` say why the last try did not send it.
CREATE TABLE server_owed (
  account TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  what TEXT NOT NULL CHECK (what IN ('rules', 'reply')),
  change INTEGER NOT NULL,
  taken INTEGER NOT NULL DEFAULT 0,
  failures INTEGER NOT NULL DEFAULT 0,
  again TEXT NOT NULL DEFAULT 'now' CHECK (again IN ('now', 'at', 'never')),
  retry_at INTEGER,
  refusal TEXT CHECK (refusal IN ('said', 'other_script', 'no_vacation', 'reply_not_begun', 'no_service')),
  detail TEXT,
  PRIMARY KEY (account, what)
) STRICT;

-- A reply switched off here and not yet heard of is still owed. A reply kept by an older build
-- that its server never took left no record, so none is made up for it.
INSERT INTO server_owed (account, what, change) SELECT account, 'reply', 1 FROM vacation_off;
DROP TABLE vacation_off;
