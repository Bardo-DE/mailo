SELECT n.id, n.account, m.subject, n.why, n.at
FROM not_done n LEFT JOIN message m ON m.id = n.message
ORDER BY n.at DESC, n.id DESC
