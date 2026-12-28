SELECT account FROM outbox WHERE begun = 1
UNION
SELECT account FROM draft WHERE state = 'sending'
