-- The words inside attached files, for search.
--
-- One row for each part that has been looked at, and how far that got: `tries` counts the times
-- its reading was begun, `done` is set once there is nothing more to try. No row is a part not
-- looked at yet. A part rewritten or deleted takes its row with it, and is read again.
CREATE TABLE attachment_text (
  id       INTEGER PRIMARY KEY,
  message  BLOB NOT NULL,
  position INTEGER NOT NULL,
  tries    INTEGER NOT NULL,
  done     INTEGER NOT NULL CHECK (done IN (0,1)),
  UNIQUE (message, position),
  FOREIGN KEY (message, position) REFERENCES attachment(message, position) ON DELETE CASCADE
) STRICT;

-- Contentless like `message_fts`, keyed by `attachment_text.id`: the text itself is not kept.
CREATE VIRTUAL TABLE attachment_fts USING fts5(text, content='', contentless_delete=1, tokenize='unicode61 remove_diacritics 2');

CREATE VIRTUAL TABLE attachment_fts_vocab USING fts5vocab(attachment_fts, 'row');
