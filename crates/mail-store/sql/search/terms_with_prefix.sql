-- The terms of the index at or after a folded prefix, with the number of messages each occurs
-- in; the caller adds the upper bound of the range, the order and the limit.
SELECT term, doc FROM message_fts_vocab WHERE term >= 
