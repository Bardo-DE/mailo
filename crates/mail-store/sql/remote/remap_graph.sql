-- Moves a row, with its message, thread id and tombstone, to another address; a row already there goes.
UPDATE OR REPLACE remote_graph SET account = ?, folder = ?, graph_id = ? WHERE account = ? AND folder = ? AND graph_id = ?
