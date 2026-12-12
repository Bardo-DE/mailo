-- Maps an address to a message; an address that was a tombstone is one no longer.
INSERT INTO remote_graph (account, folder, graph_id, message) VALUES (?, ?, ?, ?)
ON CONFLICT (account, folder, graph_id) DO UPDATE SET message = excluded.message, gone = 0, deleting = NULL
