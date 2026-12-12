SELECT u.message AS message, f.path AS folder, u.syncs AS syncs, u.passes AS passes
FROM unplaced u JOIN message m ON m.id = u.message LEFT JOIN folder f ON f.id = u.folder
WHERE m.account = ?
