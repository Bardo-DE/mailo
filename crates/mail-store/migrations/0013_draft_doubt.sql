-- Whether a copy nothing ties to a draft was left on the server unread while this link stood. It
-- may be what became of the draft, so the draft is not thrown away when the link's own copy goes.
ALTER TABLE draft_copy ADD COLUMN doubted INTEGER NOT NULL DEFAULT 0 CHECK (doubted IN (0, 1));
UPDATE draft_copy SET doubted = 1
WHERE wanted = 'kept' AND account IN (SELECT account FROM draft_refused);
