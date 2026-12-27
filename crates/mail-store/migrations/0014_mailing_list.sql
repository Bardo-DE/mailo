-- Whether a message came through a mailing list: 1 when its headers name one, 0 when they were
-- read and name none, NULL while they have not been had. Mail already held is filled in from its
-- stored bytes after a pass.
ALTER TABLE message ADD COLUMN via_list INTEGER CHECK (via_list IN (0, 1));
CREATE INDEX message_via_list ON message(thread) WHERE via_list = 1;
CREATE INDEX message_via_unread ON message(id) WHERE via_list IS NULL AND raw IS NOT NULL;
