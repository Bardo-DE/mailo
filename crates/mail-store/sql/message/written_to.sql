SELECT DISTINCT lower(a.email)
FROM message m
JOIN message_address a ON a.message = m.id AND a.kind IN ('to', 'cc')
WHERE lower(m.from_email) IN (SELECT lower(address) FROM account)
