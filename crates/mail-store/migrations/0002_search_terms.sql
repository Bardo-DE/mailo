-- The terms of the full-text index and the number of messages each occurs in, for a search box
-- to complete the word being typed from. A view over the index: it holds no rows of its own.
CREATE VIRTUAL TABLE message_fts_vocab USING fts5vocab(message_fts, 'row');
