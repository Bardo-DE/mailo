-- The row at one address: its message, thread id, the deletion it waits on and whether it is a tombstone.
SELECT message, NULL AS thrid, deleting, gone FROM remote_graph WHERE account = ? AND folder = ? AND graph_id = ?
