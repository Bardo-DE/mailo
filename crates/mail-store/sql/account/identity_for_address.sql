SELECT id, account, name, email, reply_name, reply_email, is_default,
       (SELECT s.body_text FROM signature s WHERE s.identity = identity.id AND s.for_new = 1) AS signature
FROM identity
WHERE lower(email) = lower(?)
ORDER BY is_default DESC, id
LIMIT 1
