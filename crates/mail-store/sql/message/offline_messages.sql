SELECT count(*) AS messages,
       coalesce(sum(m.raw IS NOT NULL AND NOT EXISTS (
         SELECT 1 FROM attachment a WHERE a.message = m.id AND a.remote_section IS NOT NULL
       )), 0) AS held
FROM message m
WHERE m.account = ?
