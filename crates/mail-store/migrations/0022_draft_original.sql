-- The message a forward passes on as it was written, sent under what the person wrote: a copy in
-- blobs of its own, so deleting the message does not empty the draft.
CREATE TABLE draft_original (
  draft     BLOB PRIMARY KEY REFERENCES draft(id) ON DELETE CASCADE,
  body_text TEXT NOT NULL,
  html      BLOB NOT NULL REFERENCES blob(hash) ON DELETE RESTRICT
) STRICT;
CREATE INDEX draft_original_html ON draft_original(html);

-- The pictures it shows by cid:.
CREATE TABLE draft_original_picture (
  draft      BLOB NOT NULL REFERENCES draft_original(draft) ON DELETE CASCADE,
  position   INTEGER NOT NULL,
  name       TEXT NOT NULL,
  mime       TEXT NOT NULL,
  blob       BLOB NOT NULL REFERENCES blob(hash) ON DELETE RESTRICT,
  content_id TEXT,
  PRIMARY KEY (draft, position)
) STRICT;
CREATE INDEX draft_original_picture_blob ON draft_original_picture(blob);
