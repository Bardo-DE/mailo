-- What the sender warnings read for every sender at once (`sql/message/heard.sql`), from the index
-- alone: a scan of `message` would pull in every body's page.
CREATE INDEX message_heard ON message(from_email, from_name, date, stored_at, account, role)
  WHERE from_email IS NOT NULL AND role NOT IN ('spam', 'trash');
