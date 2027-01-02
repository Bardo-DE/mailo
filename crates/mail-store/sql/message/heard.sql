SELECT from_email, from_name, count(*) AS messages, min(date) AS first, max(date) AS last
FROM message
WHERE from_email IS NOT NULL AND role NOT IN ('spam', 'trash')
GROUP BY from_email, from_name
