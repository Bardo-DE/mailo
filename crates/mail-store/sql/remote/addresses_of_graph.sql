SELECT r.message AS message, 'graph' AS protocol, f.path AS path, NULL AS uidvalidity, NULL AS uid, r.graph_id AS token
FROM remote_graph r JOIN folder f ON f.id = r.folder
WHERE r.message = ?
ORDER BY f.path, r.graph_id
