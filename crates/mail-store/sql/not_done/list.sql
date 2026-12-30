SELECT n.id, n.account, coalesce(n.subject, m.subject) AS subject, n.why, n.at,
       n.kind, n.folder, n.count
FROM not_done n LEFT JOIN message m ON m.id = n.message
ORDER BY n.at DESC, n.id DESC
