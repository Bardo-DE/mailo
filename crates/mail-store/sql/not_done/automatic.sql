INSERT INTO not_done (account, message, why, at, kind, subject, count)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1)
ON CONFLICT (account, kind, why) WHERE kind IN ('forward','reply')
DO UPDATE SET count = count + 1, at = excluded.at,
  message = excluded.message, subject = excluded.subject
