INSERT INTO unreadable_graph (account, folder, graph_id, tried_at) VALUES (?, ?, ?, ?)
ON CONFLICT (account, folder, graph_id) DO UPDATE SET tried_at = excluded.tried_at
