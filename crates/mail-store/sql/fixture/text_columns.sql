-- Every TEXT column of every table, the virtual ones and SQLite's own aside.
SELECT m.name, c.name
FROM sqlite_schema m
JOIN pragma_table_info(m.name) c
WHERE m.type = 'table' AND m.name NOT LIKE 'sqlite_%' AND c.type = 'TEXT'
ORDER BY m.name, c.cid
