-- ============================================================================
-- accounts
-- ============================================================================

-- One row per account; the id is the accounts service's slug.
CREATE TABLE account (
  id            TEXT PRIMARY KEY CHECK (length(id) BETWEEN 1 AND 64),
  address       TEXT NOT NULL UNIQUE,
  description   TEXT,
  incoming      TEXT NOT NULL,           -- JSON Incoming, opaque
  outgoing      TEXT NOT NULL,           -- JSON Outgoing, opaque
  auth          TEXT NOT NULL,           -- JSON AuthPlan, opaque
  caps          TEXT,                    -- JSON AccountCaps, opaque
  caps_at       INTEGER,
  send_limit    INTEGER,
  paused        INTEGER NOT NULL DEFAULT 0 CHECK (paused IN (0,1)),
  keep_labels   INTEGER NOT NULL DEFAULT 0 CHECK (keep_labels IN (0,1)),
  notify_from   INTEGER,
  pass_done_at  INTEGER,
  pass_failed_at INTEGER,
  pass_failed_why TEXT,
  created_at    INTEGER NOT NULL
) STRICT;

-- Send-as addresses of an account.
CREATE TABLE identity (
  id          BLOB PRIMARY KEY CHECK (length(id) = 16),
  account     TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  name        TEXT,
  email       TEXT NOT NULL,
  reply_name  TEXT,
  reply_email TEXT,
  is_default  INTEGER NOT NULL CHECK (is_default IN (0,1))
) STRICT;
CREATE INDEX identity_account ON identity(account);
CREATE INDEX identity_email ON identity(email);
CREATE UNIQUE INDEX identity_one_default ON identity(account) WHERE is_default = 1;

-- Named signatures of an identity; the one home of signature text.
CREATE TABLE signature (
  id          BLOB PRIMARY KEY CHECK (length(id) = 16),
  identity    BLOB NOT NULL REFERENCES identity(id) ON DELETE CASCADE,
  name        TEXT NOT NULL,
  body_text   TEXT NOT NULL,
  body_html   TEXT,
  for_new     INTEGER NOT NULL CHECK (for_new IN (0,1)),
  for_replies INTEGER NOT NULL CHECK (for_replies IN (0,1))
) STRICT;
CREATE INDEX signature_identity ON signature(identity);
CREATE UNIQUE INDEX signature_one_for_new ON signature(identity) WHERE for_new = 1;
CREATE UNIQUE INDEX signature_one_for_replies ON signature(identity) WHERE for_replies = 1;

-- Microsoft Graph push-relay state of an account.
CREATE TABLE graph_push (
  account       TEXT PRIMARY KEY REFERENCES account(id) ON DELETE CASCADE,
  relay         TEXT,
  registered    TEXT,
  key           TEXT,
  subscription  TEXT,
  expires       INTEGER
) STRICT;

-- ============================================================================
-- folders and labels
-- ============================================================================

-- A server folder; the one home of a folder's role.
CREATE TABLE folder (
  id          INTEGER PRIMARY KEY,
  account     TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  path        TEXT NOT NULL,
  delimiter   TEXT,
  special_use TEXT CHECK (special_use IN ('inbox','all','archive','drafts','flagged','important','junk','sent','trash')),
  role        TEXT CHECK (role IN ('inbox','archive','sent','drafts','trash','spam')),
  role_picked INTEGER NOT NULL DEFAULT 0 CHECK (role_picked IN (0,1)),
  subscribed  INTEGER NOT NULL CHECK (subscribed IN (0,1)),
  holds_mail  INTEGER NOT NULL CHECK (holds_mail IN (0,1)),
  listed      INTEGER NOT NULL DEFAULT 1 CHECK (listed IN (0,1)),
  UNIQUE (account, path)
) STRICT;
CREATE UNIQUE INDEX folder_role ON folder(account, role) WHERE role IS NOT NULL;

-- A flat label, made by the user or mirrored from the provider.
CREATE TABLE label (
  id      BLOB PRIMARY KEY CHECK (length(id) = 16),
  account TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  name    TEXT NOT NULL,
  hue     TEXT CHECK (hue IN ('red','orange','yellow','green','blue','purple','gray')),
  origin  TEXT NOT NULL CHECK (origin IN ('user','provider')),
  UNIQUE (account, name)
) STRICT;

-- ============================================================================
-- threads
-- ============================================================================

-- One row per thread: the person's state and the list's aggregates, kept by the message write fns.
CREATE TABLE thread (
  id      BLOB PRIMARY KEY CHECK (length(id) = 16),
  account TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  snoozed_until INTEGER,
  pin_rank      INTEGER,
  muted         INTEGER NOT NULL DEFAULT 0 CHECK (muted IN (0,1)),
  follow_up_at  INTEGER,
  follow_up_set INTEGER,
  follow_up_returned INTEGER NOT NULL DEFAULT 0 CHECK (follow_up_returned IN (0,1)),
  message_count  INTEGER NOT NULL,
  unread_count   INTEGER NOT NULL,
  starred_count  INTEGER NOT NULL,
  attached_count INTEGER NOT NULL,
  last_date      INTEGER NOT NULL,
  newest         BLOB NOT NULL,          -- newest message id (no FK: the thread row is written first)
  oldest         BLOB NOT NULL,          -- oldest message id (no FK: the thread row is written first)
  subject        TEXT NOT NULL,
  sort_subject   TEXT NOT NULL,
  sort_sender    TEXT NOT NULL,
  size           INTEGER NOT NULL,
  flag_hue       TEXT CHECK (flag_hue IN ('red','orange','yellow','green','blue','purple','gray')),
  CHECK ((follow_up_at IS NULL) = (follow_up_set IS NULL))
) STRICT;
CREATE INDEX thread_by_date   ON thread(account, last_date DESC, id DESC);
CREATE INDEX thread_by_date_all ON thread(last_date DESC, id DESC);
CREATE INDEX thread_unread    ON thread(account, unread_count, last_date DESC) WHERE unread_count > 0;
CREATE INDEX thread_follow_up ON thread(follow_up_at) WHERE follow_up_at IS NOT NULL;
CREATE INDEX thread_snoozed   ON thread(snoozed_until) WHERE snoozed_until IS NOT NULL;
CREATE INDEX thread_by_subject ON thread(sort_subject, last_date, id);
CREATE INDEX thread_by_sender  ON thread(sort_sender, last_date, id);
CREATE INDEX thread_by_size    ON thread(size, last_date, id);
CREATE INDEX thread_by_unread  ON thread(unread_count, last_date, id);
CREATE INDEX thread_by_starred ON thread(starred_count, last_date, id);
CREATE INDEX thread_by_pin     ON thread(pin_rank, last_date, id) WHERE pin_rank IS NOT NULL;

-- The mailbox roles a thread has a message in.
CREATE TABLE thread_role (
  thread BLOB NOT NULL REFERENCES thread(id) ON DELETE CASCADE,
  role   TEXT NOT NULL CHECK (role IN ('inbox','archive','sent','drafts','trash','spam')),
  PRIMARY KEY (thread, role)
) STRICT;
CREATE INDEX thread_role_by_role ON thread_role(role, thread);

-- The labels a thread has a message with.
CREATE TABLE thread_label (
  thread BLOB NOT NULL REFERENCES thread(id) ON DELETE CASCADE,
  label  BLOB NOT NULL REFERENCES label(id) ON DELETE CASCADE,
  PRIMARY KEY (thread, label)
) STRICT;
CREATE INDEX thread_label_by_label ON thread_label(label, thread);

-- ============================================================================
-- messages
-- ============================================================================

-- One row per message; the implicit rowid keys the search index.
CREATE TABLE message (
  id      BLOB PRIMARY KEY CHECK (length(id) = 16),
  account TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  thread  BLOB NOT NULL REFERENCES thread(id) ON DELETE RESTRICT,
  key_rfc       TEXT,
  key_gmail     INTEGER,
  key_synthetic BLOB,
  rfc_message_id TEXT,
  in_reply_to    TEXT,
  date    INTEGER NOT NULL,
  subject TEXT NOT NULL,
  from_name  TEXT,
  from_email TEXT,
  read    INTEGER NOT NULL CHECK (read IN (0,1)),
  starred INTEGER NOT NULL CHECK (starred IN (0,1)),
  flag_hue TEXT NOT NULL DEFAULT 'red' CHECK (flag_hue IN ('red','orange','yellow','green','blue','purple','gray')),
  role    TEXT NOT NULL CHECK (role IN ('inbox','archive','sent','drafts','trash','spam')),
  raw     BLOB REFERENCES blob(hash) ON DELETE RESTRICT,
  body_text TEXT,
  size        INTEGER NOT NULL,
  server_size INTEGER,
  stored_at   INTEGER NOT NULL,
  binned_at   INTEGER,
  binned_soon INTEGER NOT NULL DEFAULT 0 CHECK (binned_soon IN (0,1)),
  found_at    INTEGER,
  receipt_answer TEXT CHECK (receipt_answer IN ('sent','declined')),
  receipt_at     INTEGER,
  invite_answer   TEXT CHECK (invite_answer IN ('accepted','declined','tentative')),
  invite_sequence INTEGER,
  invite_comment  TEXT,
  invite_at       INTEGER,
  contacts_counted INTEGER NOT NULL DEFAULT 0 CHECK (contacts_counted IN (0,1)),
  CHECK ((key_rfc IS NOT NULL) + (key_gmail IS NOT NULL) + (key_synthetic IS NOT NULL) = 1)
) STRICT;
CREATE UNIQUE INDEX message_key_rfc   ON message(account, key_rfc)       WHERE key_rfc IS NOT NULL;
CREATE UNIQUE INDEX message_key_gmail ON message(account, key_gmail)     WHERE key_gmail IS NOT NULL;
CREATE UNIQUE INDEX message_key_syn   ON message(account, key_synthetic) WHERE key_synthetic IS NOT NULL;
CREATE INDEX message_thread     ON message(thread, date, id);
CREATE INDEX message_by_date    ON message(account, date DESC, id DESC);
CREATE INDEX message_by_role    ON message(account, role);
CREATE INDEX message_rfc_id     ON message(account, rfc_message_id) WHERE rfc_message_id IS NOT NULL;
CREATE INDEX message_unfetched  ON message(account, date DESC) WHERE raw IS NULL;
CREATE INDEX message_from       ON message(from_email);
CREATE INDEX message_by_size    ON message(size, thread);
CREATE INDEX message_binned     ON message(binned_at) WHERE binned_at IS NOT NULL;
CREATE INDEX message_by_raw     ON message(raw) WHERE raw IS NOT NULL;

-- To, Cc, Bcc and Reply-To of a message, in order.
CREATE TABLE message_address (
  message  BLOB NOT NULL REFERENCES message(id) ON DELETE CASCADE,
  kind     TEXT NOT NULL CHECK (kind IN ('to','cc','bcc','reply_to')),
  position INTEGER NOT NULL,
  name     TEXT,
  email    TEXT NOT NULL,
  PRIMARY KEY (message, kind, position)
) STRICT;
CREATE INDEX message_address_email ON message_address(email, kind);

-- The References: header of a message, oldest first.
CREATE TABLE message_ref (
  message  BLOB NOT NULL REFERENCES message(id) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  rfc_id   TEXT NOT NULL,
  PRIMARY KEY (message, position)
) STRICT;
CREATE INDEX message_ref_rfc ON message_ref(rfc_id);

-- The labels on a message.
CREATE TABLE message_label (
  message BLOB NOT NULL REFERENCES message(id) ON DELETE CASCADE,
  label   BLOB NOT NULL REFERENCES label(id) ON DELETE CASCADE,
  PRIMARY KEY (message, label)
) STRICT;
CREATE INDEX message_label_by_label ON message_label(label);

-- The parts of a message that are files; the bytes are held, in the raw message, or on the server.
CREATE TABLE attachment (
  message  BLOB NOT NULL REFERENCES message(id) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  name       TEXT,
  mime       TEXT NOT NULL,
  size       INTEGER NOT NULL,
  content_id TEXT,
  inline     INTEGER NOT NULL CHECK (inline IN (0,1)),
  blob           BLOB REFERENCES blob(hash) ON DELETE RESTRICT,
  part_in_raw    INTEGER,
  remote_section TEXT,
  CHECK ((blob IS NOT NULL) + (part_in_raw IS NOT NULL) + (remote_section IS NOT NULL) = 1),
  PRIMARY KEY (message, position)
) STRICT;
CREATE INDEX attachment_on_server ON attachment(message) WHERE remote_section IS NOT NULL;
CREATE INDEX attachment_blob ON attachment(blob) WHERE blob IS NOT NULL;

-- ============================================================================
-- server addresses and sync
-- ============================================================================

-- IMAP address of a message; `gone` marks a tombstone until the server drops the uid.
CREATE TABLE remote_imap (
  folder      INTEGER NOT NULL REFERENCES folder(id) ON DELETE CASCADE,
  uidvalidity INTEGER NOT NULL,
  uid         INTEGER NOT NULL,
  message     BLOB REFERENCES message(id) ON DELETE SET NULL,
  thrid       TEXT,                      -- Gmail X-GM-THRID
  deleting    INTEGER REFERENCES outbox(id) ON DELETE SET NULL,
  gone        INTEGER NOT NULL DEFAULT 0 CHECK (gone IN (0,1)),  -- deleted here, not yet on the server
  PRIMARY KEY (folder, uidvalidity, uid),
  CHECK (gone = 0 OR message IS NULL)
) STRICT;
CREATE INDEX remote_imap_message ON remote_imap(message) WHERE message IS NOT NULL;
CREATE INDEX remote_imap_thrid   ON remote_imap(thrid) WHERE thrid IS NOT NULL;
CREATE INDEX remote_imap_deleting ON remote_imap(deleting) WHERE deleting IS NOT NULL;

-- POP3 address of a message (UIDL); `gone` marks a tombstone.
CREATE TABLE remote_pop3 (
  account  TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  uidl     TEXT NOT NULL,
  message  BLOB REFERENCES message(id) ON DELETE SET NULL,
  deleting INTEGER REFERENCES outbox(id) ON DELETE SET NULL,
  gone        INTEGER NOT NULL DEFAULT 0 CHECK (gone IN (0,1)),  -- deleted here, not yet on the server
  PRIMARY KEY (account, uidl),
  CHECK (gone = 0 OR message IS NULL)
) STRICT;
CREATE INDEX remote_pop3_message ON remote_pop3(message) WHERE message IS NOT NULL;
CREATE INDEX remote_pop3_deleting ON remote_pop3(deleting) WHERE deleting IS NOT NULL;

-- Microsoft Graph address of a message; `gone` marks a tombstone.
CREATE TABLE remote_graph (
  account  TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  folder   INTEGER NOT NULL REFERENCES folder(id) ON DELETE CASCADE,
  graph_id TEXT NOT NULL,
  message  BLOB REFERENCES message(id) ON DELETE SET NULL,
  deleting INTEGER REFERENCES outbox(id) ON DELETE SET NULL,
  gone        INTEGER NOT NULL DEFAULT 0 CHECK (gone IN (0,1)),  -- deleted here, not yet on the server
  PRIMARY KEY (account, folder, graph_id),
  CHECK (gone = 0 OR message IS NULL)
) STRICT;
CREATE INDEX remote_graph_message ON remote_graph(message) WHERE message IS NOT NULL;
CREATE INDEX remote_graph_folder ON remote_graph(folder);
CREATE INDEX remote_graph_deleting ON remote_graph(deleting) WHERE deleting IS NOT NULL;

-- JMAP address of a message; `gone` marks a tombstone.
CREATE TABLE remote_jmap (
  account  TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  email_id TEXT NOT NULL,
  message  BLOB REFERENCES message(id) ON DELETE SET NULL,
  deleting INTEGER REFERENCES outbox(id) ON DELETE SET NULL,
  gone        INTEGER NOT NULL DEFAULT 0 CHECK (gone IN (0,1)),  -- deleted here, not yet on the server
  PRIMARY KEY (account, email_id),
  CHECK (gone = 0 OR message IS NULL)
) STRICT;
CREATE INDEX remote_jmap_message ON remote_jmap(message) WHERE message IS NOT NULL;
CREATE INDEX remote_jmap_deleting ON remote_jmap(deleting) WHERE deleting IS NOT NULL;

-- A message moved on the server to no known address, waiting for a sync to find it.
CREATE TABLE unplaced (
  message BLOB PRIMARY KEY CHECK (length(message) = 16) REFERENCES message(id) ON DELETE CASCADE,
  folder  INTEGER REFERENCES folder(id) ON DELETE SET NULL,
  syncs   INTEGER NOT NULL DEFAULT 0,
  passes  INTEGER NOT NULL DEFAULT 0
) STRICT;

-- IMAP messages that could not be parsed, by last try.
CREATE TABLE unreadable_imap (
  folder      INTEGER NOT NULL REFERENCES folder(id) ON DELETE CASCADE,
  uidvalidity INTEGER NOT NULL,
  uid         INTEGER NOT NULL,
  tried_at    INTEGER NOT NULL,
  PRIMARY KEY (folder, uidvalidity, uid)
) STRICT;

-- POP3 messages that could not be parsed, by last try.
CREATE TABLE unreadable_pop3 (
  account  TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  uidl     TEXT NOT NULL,
  tried_at INTEGER NOT NULL,
  PRIMARY KEY (account, uidl)
) STRICT;

-- Graph messages that could not be parsed, by last try.
CREATE TABLE unreadable_graph (
  account  TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  folder   INTEGER NOT NULL REFERENCES folder(id) ON DELETE CASCADE,
  graph_id TEXT NOT NULL,
  tried_at INTEGER NOT NULL,
  PRIMARY KEY (account, folder, graph_id)
) STRICT;

-- JMAP messages that could not be parsed, by last try.
CREATE TABLE unreadable_jmap (
  account  TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  email_id TEXT NOT NULL,
  tried_at INTEGER NOT NULL,
  PRIMARY KEY (account, email_id)
) STRICT;

-- Sync progress per folder; a NULL folder is account-wide (JMAP, Graph delta).
CREATE TABLE sync_state (
  account TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  folder  INTEGER REFERENCES folder(id) ON DELETE CASCADE,
  cursor        TEXT NOT NULL,           -- JSON SyncCursor, opaque
  held_through  TEXT,                    -- JSON SyncCursor, opaque
  synced_at     INTEGER NOT NULL,
  flags_swept_at    INTEGER,
  expunges_swept_at INTEGER
) STRICT;
CREATE UNIQUE INDEX sync_state_folder  ON sync_state(account, folder) WHERE folder IS NOT NULL;
CREATE UNIQUE INDEX sync_state_account ON sync_state(account) WHERE folder IS NULL;
CREATE INDEX sync_state_folder_fk ON sync_state(folder) WHERE folder IS NOT NULL;

-- ============================================================================
-- outbox and drafts
-- ============================================================================

-- Queue of remote work, drained in id order.
CREATE TABLE outbox (
  id      INTEGER PRIMARY KEY,
  account TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  kind    TEXT NOT NULL CHECK (kind IN ('fetch_caps','list_folders','fetch_envelopes','fetch_headers','fetch_body','set_flags','set_mailbox','set_labels','file','add_keyword','append','submit','fetch_flags','list_remote','expunge','destroy','fetch_structure','fetch_sections','watch','folder','keep_draft','drop_draft','copy','set_flag')),
  op      TEXT NOT NULL,                 -- JSON ProtoOp, opaque
  draft   BLOB,                          -- the submission's id: a draft's, or a redirect's, receipt's
                                         -- or answer's with no draft row; draft::remove withdraws
  raw     BLOB REFERENCES blob(hash) ON DELETE RESTRICT,
  folder  INTEGER REFERENCES folder(id) ON DELETE SET NULL,
  forward_id BLOB CHECK (forward_id IS NULL OR length(forward_id) = 16),
  attempts     INTEGER NOT NULL DEFAULT 0,
  next_attempt INTEGER NOT NULL,
  last_error   TEXT,
  created_at   INTEGER NOT NULL,
  undo         TEXT NOT NULL,            -- JSON Patch, opaque
  superseded   INTEGER NOT NULL DEFAULT 0 CHECK (superseded IN (0,1))
) STRICT;
CREATE INDEX outbox_due     ON outbox(account, next_attempt);
CREATE INDEX outbox_forward ON outbox(forward_id) WHERE forward_id IS NOT NULL;
CREATE INDEX outbox_draft   ON outbox(draft) WHERE draft IS NOT NULL;
CREATE INDEX outbox_folder  ON outbox(folder) WHERE folder IS NOT NULL;
CREATE INDEX outbox_raw     ON outbox(raw) WHERE raw IS NOT NULL;

-- The local messages an outbox entry is about.
CREATE TABLE outbox_message (
  outbox  INTEGER NOT NULL REFERENCES outbox(id) ON DELETE CASCADE,
  message BLOB NOT NULL REFERENCES message(id) ON DELETE CASCADE,
  PRIMARY KEY (outbox, message)
) STRICT;
CREATE INDEX outbox_message_by_message ON outbox_message(message);

-- Blobs an undo of an outbox entry would restore.
CREATE TABLE outbox_blob (
  outbox INTEGER NOT NULL REFERENCES outbox(id) ON DELETE CASCADE,
  blob   BLOB NOT NULL REFERENCES blob(hash) ON DELETE RESTRICT,
  PRIMARY KEY (outbox, blob)
) STRICT;
CREATE INDEX outbox_blob_by_blob ON outbox_blob(blob);

-- Local changes of an unconfirmed outbox entry to one message.
CREATE TABLE pending_change (
  message BLOB NOT NULL REFERENCES message(id) ON DELETE CASCADE,
  outbox  INTEGER NOT NULL REFERENCES outbox(id) ON DELETE CASCADE,
  changes TEXT NOT NULL,                 -- JSON Vec<Change>, opaque
  PRIMARY KEY (message, outbox)
) STRICT;
CREATE INDEX pending_change_by_outbox ON pending_change(outbox);

-- A compose draft.
CREATE TABLE draft (
  id        BLOB PRIMARY KEY CHECK (length(id) = 16),
  account   TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  identity  BLOB NOT NULL REFERENCES identity(id) ON DELETE RESTRICT,
  subject   TEXT NOT NULL,
  in_reply_to BLOB REFERENCES message(id) ON DELETE SET NULL,
  forward_of  BLOB REFERENCES message(id) ON DELETE SET NULL,
  body_text TEXT NOT NULL,
  body_html TEXT,
  state     TEXT NOT NULL CHECK (state IN ('editing','queued','scheduled','sending','failed','sent')),
  state_at  INTEGER,                     -- scheduled: leaves at; sent: sent at
  failed_reason TEXT,
  failed_retry  TEXT,                    -- JSON Retry, opaque
  sent_message  BLOB REFERENCES message(id) ON DELETE SET NULL,
  updated_at INTEGER NOT NULL,
  receipt   TEXT NOT NULL DEFAULT 'unrequested' CHECK (receipt IN ('unrequested','requested')),
  openpgp   TEXT CHECK (openpgp IN ('sign','encrypt','sign_and_encrypt')),
  smime     TEXT CHECK (smime IN ('sign','encrypt','sign_and_encrypt')),
  priority  TEXT NOT NULL DEFAULT 'normal' CHECK (priority IN ('high','normal','low')),
  delivery  TEXT NOT NULL DEFAULT 'unrequested' CHECK (delivery IN ('unrequested','requested')),
  automatic INTEGER NOT NULL DEFAULT 0 CHECK (automatic IN (0,1)),
  CHECK (state NOT IN ('scheduled','sent') OR state_at IS NOT NULL),
  CHECK (state = 'failed' OR (failed_reason IS NULL AND failed_retry IS NULL))
) STRICT;
CREATE INDEX draft_account ON draft(account);
CREATE INDEX draft_identity ON draft(identity);
CREATE INDEX draft_in_reply_to ON draft(in_reply_to) WHERE in_reply_to IS NOT NULL;
CREATE INDEX draft_forward_of ON draft(forward_of) WHERE forward_of IS NOT NULL;
CREATE INDEX draft_sent_message ON draft(sent_message) WHERE sent_message IS NOT NULL;

-- To, Cc, Bcc and Reply-To of a draft, in order.
CREATE TABLE draft_address (
  draft    BLOB NOT NULL REFERENCES draft(id) ON DELETE CASCADE,
  kind     TEXT NOT NULL CHECK (kind IN ('to','cc','bcc','reply_to')),
  position INTEGER NOT NULL,
  name     TEXT,
  email    TEXT NOT NULL,
  PRIMARY KEY (draft, kind, position)
) STRICT;

-- Files attached to a draft, already in the blob store.
CREATE TABLE draft_attachment (
  draft    BLOB NOT NULL REFERENCES draft(id) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  name     TEXT NOT NULL,
  mime     TEXT NOT NULL,
  blob     BLOB NOT NULL REFERENCES blob(hash) ON DELETE RESTRICT,
  content_id TEXT,
  PRIMARY KEY (draft, position)
) STRICT;
CREATE INDEX draft_attachment_blob ON draft_attachment(blob);

-- A reminder asked in the composer, parked until the message leaves; it outlives its draft.
CREATE TABLE follow_up_held (
  draft      BLOB PRIMARY KEY CHECK (length(draft) = 16),  -- no FK: the draft is gone by the time the message leaves
  account    TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  message_id TEXT NOT NULL,
  thread     BLOB REFERENCES thread(id) ON DELETE SET NULL,
  due_at     INTEGER NOT NULL,
  set_at     INTEGER NOT NULL
) STRICT;
CREATE INDEX follow_up_held_account ON follow_up_held(account);
CREATE INDEX follow_up_held_thread ON follow_up_held(thread) WHERE thread IS NOT NULL;

-- A compose template.
CREATE TABLE template (
  id        BLOB PRIMARY KEY CHECK (length(id) = 16),
  account   TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  identity  BLOB NOT NULL REFERENCES identity(id) ON DELETE RESTRICT,
  name      TEXT NOT NULL,
  subject   TEXT NOT NULL,
  body_text TEXT NOT NULL,
  body_html TEXT,
  receipt   TEXT NOT NULL DEFAULT 'unrequested' CHECK (receipt IN ('unrequested','requested')),
  openpgp   TEXT CHECK (openpgp IN ('sign','encrypt','sign_and_encrypt')),
  smime     TEXT CHECK (smime IN ('sign','encrypt','sign_and_encrypt')),
  updated_at INTEGER NOT NULL
) STRICT;
CREATE INDEX template_account ON template(account);
CREATE INDEX template_identity ON template(identity);

-- To, Cc, Bcc and Reply-To of a template, in order.
CREATE TABLE template_address (
  template BLOB NOT NULL REFERENCES template(id) ON DELETE CASCADE,
  kind     TEXT NOT NULL CHECK (kind IN ('to','cc','bcc','reply_to')),
  position INTEGER NOT NULL,
  name     TEXT,
  email    TEXT NOT NULL,
  PRIMARY KEY (template, kind, position)
) STRICT;

-- Files attached to a template, already in the blob store.
CREATE TABLE template_attachment (
  template BLOB NOT NULL REFERENCES template(id) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  name     TEXT NOT NULL,
  mime     TEXT NOT NULL,
  blob     BLOB NOT NULL REFERENCES blob(hash) ON DELETE RESTRICT,
  content_id TEXT,
  PRIMARY KEY (template, position)
) STRICT;
CREATE INDEX template_attachment_blob ON template_attachment(blob);

-- ============================================================================
-- contacts
-- ============================================================================

-- An address-book entry used for autocomplete; the address is lower-cased and trimmed.
CREATE TABLE contact (
  address  TEXT PRIMARY KEY,
  name     TEXT,
  name_rank TEXT NOT NULL CHECK (name_rank IN ('unnamed','received','written','given')),
  name_at  INTEGER,
  written_count  INTEGER NOT NULL DEFAULT 0,
  written_last   INTEGER,
  received_count INTEGER NOT NULL DEFAULT 0,
  received_last  INTEGER,
  score    REAL,
  kind     TEXT NOT NULL CHECK (kind IN ('person','bulk','own')),
  origin   TEXT NOT NULL CHECK (origin IN ('history','manual','book')),
  origin_book TEXT,                      -- source name carddav:<collection url>, not a row reference
  account  TEXT REFERENCES account(id) ON DELETE SET NULL,
  CHECK ((origin = 'book') = (origin_book IS NOT NULL))
) STRICT;
CREATE INDEX contact_by_score ON contact(score DESC);
CREATE INDEX contact_account ON contact(account) WHERE account IS NOT NULL;

-- Words an address may be found by, for prefix search by index.
CREATE TABLE contact_key (
  key     TEXT NOT NULL,
  address TEXT NOT NULL REFERENCES contact(address) ON DELETE CASCADE,
  PRIMARY KEY (key, address)
) STRICT;
CREATE INDEX contact_key_by_address ON contact_key(address);

-- Submissions counted when the outbox confirmed them, waiting for their Sent copy.
CREATE TABLE contact_sent (
  id          INTEGER PRIMARY KEY,
  fingerprint TEXT NOT NULL,
  at          INTEGER NOT NULL
) STRICT;
CREATE INDEX contacts_sent_fingerprint ON contact_sent(fingerprint, id);

-- A CardDAV address book and its sync token.
CREATE TABLE address_book (
  url     TEXT PRIMARY KEY,
  token   TEXT,
  account TEXT REFERENCES account(id) ON DELETE SET NULL,
  login   TEXT
) STRICT;
CREATE INDEX address_book_account ON address_book(account) WHERE account IS NOT NULL;

-- A person's vCard; a NULL book is local.
CREATE TABLE card (
  id    TEXT PRIMARY KEY,
  book  TEXT REFERENCES address_book(url) ON DELETE CASCADE,
  href  TEXT,
  uid   TEXT,
  etag  TEXT,
  name  TEXT NOT NULL,
  vcard TEXT NOT NULL,
  edit  TEXT CHECK (edit IN ('synced','edited','refused')),
  CHECK ((book IS NULL) = (href IS NULL) AND (book IS NULL) = (edit IS NULL))
) STRICT;
CREATE INDEX card_book ON card(book) WHERE book IS NOT NULL;

-- The addresses of a card, in card order.
CREATE TABLE card_address (
  card     TEXT NOT NULL REFERENCES card(id) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  address  TEXT NOT NULL,
  PRIMARY KEY (card, position)
) STRICT;
CREATE INDEX card_address_by_address ON card_address(address, card);

-- A contact group (vCard KIND:group); a NULL book is local.
CREATE TABLE card_group (
  id    TEXT PRIMARY KEY,
  book  TEXT REFERENCES address_book(url) ON DELETE CASCADE,
  href  TEXT,
  uid   TEXT,
  etag  TEXT,
  name  TEXT NOT NULL,
  vcard TEXT NOT NULL,
  edit  TEXT CHECK (edit IN ('synced','edited','refused')),
  CHECK ((book IS NULL) = (href IS NULL) AND (book IS NULL) = (edit IS NULL))
) STRICT;
CREATE INDEX card_group_book ON card_group(book) WHERE book IS NOT NULL;

-- The MEMBER URIs of a group, kept as written.
CREATE TABLE card_group_member (
  card_group TEXT NOT NULL REFERENCES card_group(id) ON DELETE CASCADE,
  position   INTEGER NOT NULL,
  member     TEXT NOT NULL,
  PRIMARY KEY (card_group, position)
) STRICT;

-- The VIP list; the address is lower-cased.
CREATE TABLE vip (
  address TEXT PRIMARY KEY,
  name    TEXT
) STRICT;

-- ============================================================================
-- keys
-- ============================================================================

-- An OpenPGP public key; the fingerprint is upper-case hex.
CREATE TABLE pgp_key (
  fingerprint TEXT PRIMARY KEY,
  key         BLOB NOT NULL,
  source      TEXT NOT NULL CHECK (source IN ('generated','imported','wkd','autocrypt','gossip')),
  trust       TEXT NOT NULL DEFAULT 'unverified' CHECK (trust IN ('unverified','verified')),
  secret      TEXT NOT NULL DEFAULT 'absent' CHECK (secret IN ('absent','held')),
  first_seen  INTEGER NOT NULL,
  last_seen   INTEGER NOT NULL,
  created     INTEGER,
  expires     INTEGER
) STRICT;

-- The addresses a key names, lower-cased.
CREATE TABLE pgp_key_email (
  fingerprint TEXT NOT NULL REFERENCES pgp_key(fingerprint) ON DELETE CASCADE,
  email       TEXT NOT NULL,
  PRIMARY KEY (fingerprint, email)
) STRICT;
CREATE INDEX pgp_key_email_by_email ON pgp_key_email(email);

-- The primary and subkey ids of a key, upper-case hex.
CREATE TABLE pgp_key_id (
  fingerprint TEXT NOT NULL REFERENCES pgp_key(fingerprint) ON DELETE CASCADE,
  key_id      TEXT NOT NULL,
  PRIMARY KEY (fingerprint, key_id)
) STRICT;
CREATE INDEX pgp_key_id_by_id ON pgp_key_id(key_id);

-- The user ids of a key, in key order.
CREATE TABLE pgp_key_uid (
  fingerprint TEXT NOT NULL REFERENCES pgp_key(fingerprint) ON DELETE CASCADE,
  position    INTEGER NOT NULL,
  uid         TEXT NOT NULL,
  PRIMARY KEY (fingerprint, position)
) STRICT;

-- The key an address announced by Autocrypt, and the one gossiped about it.
CREATE TABLE autocrypt_peer (
  address     TEXT PRIMARY KEY,
  last_seen   INTEGER,                   -- NULL: known only by gossip
  autocrypt_timestamp INTEGER,
  key         TEXT REFERENCES pgp_key(fingerprint) ON DELETE SET NULL,
  prefer_encrypt TEXT NOT NULL CHECK (prefer_encrypt IN ('no_preference','mutual')),
  gossip_timestamp INTEGER,
  gossip_key  TEXT REFERENCES pgp_key(fingerprint) ON DELETE SET NULL
) STRICT;
CREATE INDEX autocrypt_peer_key ON autocrypt_peer(key) WHERE key IS NOT NULL;
CREATE INDEX autocrypt_peer_gossip_key ON autocrypt_peer(gossip_key) WHERE gossip_key IS NOT NULL;

-- An S/MIME certificate; the fingerprint is upper-case hex SHA-256 of the DER.
CREATE TABLE smime_cert (
  fingerprint TEXT PRIMARY KEY,
  subject     TEXT NOT NULL,
  issuer      TEXT NOT NULL,
  serial      TEXT NOT NULL,
  not_before  INTEGER NOT NULL,
  not_after   INTEGER NOT NULL,
  der         BLOB NOT NULL,
  source      TEXT NOT NULL CHECK (source IN ('identity','imported','received')),
  trust       TEXT NOT NULL DEFAULT 'unverified' CHECK (trust IN ('unverified','verified')),
  secret      TEXT NOT NULL DEFAULT 'absent' CHECK (secret IN ('absent','held')),
  first_seen  INTEGER NOT NULL,
  last_seen   INTEGER NOT NULL
) STRICT;

-- The addresses a certificate names, lower-cased.
CREATE TABLE smime_cert_email (
  cert  TEXT NOT NULL REFERENCES smime_cert(fingerprint) ON DELETE CASCADE,
  email TEXT NOT NULL,
  PRIMARY KEY (cert, email)
) STRICT;
CREATE INDEX smime_cert_email_by_email ON smime_cert_email(email);

-- The issuer certificates sent with a certificate, in chain order.
CREATE TABLE smime_cert_chain (
  cert     TEXT NOT NULL REFERENCES smime_cert(fingerprint) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  der      BLOB NOT NULL,
  PRIMARY KEY (cert, position)
) STRICT;

-- ============================================================================
-- rule and saved_view
-- ============================================================================

-- A filter rule of an account.
CREATE TABLE rule (
  id      BLOB PRIMARY KEY CHECK (length(id) = 16),
  account TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  name    TEXT NOT NULL,
  position INTEGER NOT NULL,
  state   TEXT NOT NULL CHECK (state IN ('enabled','disabled')),
  filter  TEXT NOT NULL,                 -- JSON Filter, opaque
  actions TEXT NOT NULL,                 -- JSON Vec<RuleAction>, opaque
  after   TEXT NOT NULL CHECK (after IN ('continue','stop')),
  made_at INTEGER NOT NULL,
  reply_days INTEGER NOT NULL DEFAULT 4,
  UNIQUE (account, name)
) STRICT;
CREATE INDEX rules_account ON rule(account, position);

-- Who a rule already auto-replied to, for the reply window.
CREATE TABLE rule_replied (
  rule       BLOB NOT NULL REFERENCES rule(id) ON DELETE CASCADE,
  sender     TEXT NOT NULL,
  replied_at INTEGER NOT NULL,
  PRIMARY KEY (rule, sender)
) STRICT;

-- The vacation auto-reply of an account.
CREATE TABLE vacation (
  account    TEXT PRIMARY KEY REFERENCES account(id) ON DELETE CASCADE,
  vacation   TEXT NOT NULL,              -- JSON Vacation, opaque
  updated_at INTEGER NOT NULL
) STRICT;

-- A saved view.
CREATE TABLE saved_view (
  id       BLOB PRIMARY KEY CHECK (length(id) = 16),
  view     TEXT NOT NULL,                -- JSON View, opaque
  position INTEGER NOT NULL
) STRICT;
CREATE INDEX views_position ON saved_view(position);

-- ============================================================================
-- junk
-- ============================================================================

-- How many learned messages of an account held each word.
CREATE TABLE junk_word (
  account TEXT NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  word    TEXT NOT NULL,
  spam    INTEGER NOT NULL DEFAULT 0,
  ham     INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (account, word)
) STRICT;

-- How many messages of an account were learned as spam and as ham.
CREATE TABLE junk_total (
  account TEXT PRIMARY KEY REFERENCES account(id) ON DELETE CASCADE,
  spam    INTEGER NOT NULL DEFAULT 0,
  ham     INTEGER NOT NULL DEFAULT 0
) STRICT;

-- What a message was learned as.
CREATE TABLE junk_learned (
  message BLOB PRIMARY KEY CHECK (length(message) = 16) REFERENCES message(id) ON DELETE CASCADE,
  verdict TEXT NOT NULL CHECK (verdict IN ('spam','ham'))
) STRICT;

-- The words a message taught, so a re-judgement subtracts exactly those.
CREATE TABLE junk_learned_word (
  message BLOB NOT NULL REFERENCES junk_learned(message) ON DELETE CASCADE,
  word    TEXT NOT NULL,
  PRIMARY KEY (message, word)
) STRICT;

-- ============================================================================
-- history
-- ============================================================================

-- Recently opened threads.
CREATE TABLE opened (
  thread    BLOB PRIMARY KEY CHECK (length(thread) = 16) REFERENCES thread(id) ON DELETE CASCADE,
  opened_at INTEGER NOT NULL
) STRICT;
CREATE INDEX opened_by_time ON opened(opened_at);

-- ============================================================================
-- blobs
-- ============================================================================

-- Content-addressed bytes; those over the inline limit live in a file named by the hash.
-- Every blob's bytes are kept zstd-compressed (in blob_inline or the file named by the hash).
CREATE TABLE blob (
  hash      BLOB PRIMARY KEY CHECK (length(hash) = 32),  -- of the bytes as put, not as stored
  size      INTEGER NOT NULL CHECK (size >= 0),          -- of the bytes as put
  stored_at INTEGER NOT NULL
) STRICT;

-- The bytes of a small blob.
CREATE TABLE blob_inline (
  hash  BLOB PRIMARY KEY REFERENCES blob(hash) ON DELETE CASCADE,
  bytes BLOB NOT NULL
) STRICT;

-- ============================================================================
-- search
-- ============================================================================

-- Full-text index of messages; the rowid is the message rowid.
CREATE VIRTUAL TABLE message_fts USING fts5(text, content='', contentless_delete=1, tokenize='unicode61 remove_diacritics 2');
