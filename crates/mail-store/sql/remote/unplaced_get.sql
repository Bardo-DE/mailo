SELECT f.path AS folder, u.syncs AS syncs, u.passes AS passes
FROM unplaced u LEFT JOIN folder f ON f.id = u.folder
WHERE u.message = ?
