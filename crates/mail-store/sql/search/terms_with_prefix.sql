-- The terms of the two indexes, of messages and of attached files, at or after a folded prefix,
-- with the number of messages and files each occurs in; the caller adds the upper bound of the
-- range, the grouping, the order and the limit.
SELECT term, sum(doc) AS doc FROM (
  SELECT term, doc FROM message_fts_vocab
  UNION ALL
  SELECT term, doc FROM attachment_fts_vocab
) WHERE term >= 
