-- Whether a message has been replied to (1) or forwarded (2), as bits of one column
-- (`mail_domain::ReplyMarks`), and on a thread those of its newest message that has either.
ALTER TABLE message ADD COLUMN reply_marks INTEGER NOT NULL DEFAULT 0
  CHECK (reply_marks BETWEEN 0 AND 3);
ALTER TABLE thread ADD COLUMN reply_marks INTEGER NOT NULL DEFAULT 0
  CHECK (reply_marks BETWEEN 0 AND 3);

-- Mail held already has marks nobody asked for. An IMAP folder's next look at its flags reads
-- them all, having no change number to start from, and a JMAP account is listed again.
UPDATE sync_state SET cursor = json_set(cursor, '$.v.modseq', NULL), flags_swept_at = NULL
  WHERE json_extract(cursor, '$.kind') = 'imap';
DELETE FROM sync_state WHERE json_extract(cursor, '$.kind') = 'jmap';
