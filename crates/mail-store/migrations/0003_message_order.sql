-- The orders a list of messages is read in (`message::page`): each an index of its column, then
-- the date and the id, which make the position in it unique. A list of one account in date
-- order reads `message_by_date`.
CREATE INDEX message_by_date_all ON message(date DESC, id DESC);
CREATE INDEX message_by_subject  ON message(subject, date, id);
CREATE INDEX message_by_sender   ON message(coalesce(from_email, ''), date, id);
CREATE INDEX message_by_size_date ON message(size, date, id);
