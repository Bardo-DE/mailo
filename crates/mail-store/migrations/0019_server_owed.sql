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

-- Whether the server took a reply kept or switched off before this table is not known. It may have
-- it, so it counts as one that took one: a reply that may be running there is never let go of. One
-- that is kept is not said to be owed; one switched off and not yet heard of is.
INSERT INTO server_owed (account, what, change, taken) SELECT account, 'reply', 1, 1 FROM vacation;
INSERT INTO server_owed (account, what, change, taken)
SELECT account, 'reply', 2, 1 FROM vacation_off WHERE true
ON CONFLICT (account, what) DO UPDATE SET change = 2;
DROP TABLE vacation_off;
