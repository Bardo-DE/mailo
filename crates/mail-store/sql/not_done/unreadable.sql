INSERT INTO not_done (account, why, at, kind, folder, count)
VALUES (?1, '', ?2, 'unreadable', ?3, ?4)
ON CONFLICT (account, folder) WHERE kind = 'unreadable'
DO UPDATE SET count = count + excluded.count, at = excluded.at
