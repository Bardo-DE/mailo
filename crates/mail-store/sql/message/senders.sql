SELECT lower(from_email) AS email, count(DISTINCT thread) AS threads, max(date) AS last, from_name
FROM message
WHERE from_email IS NOT NULL
GROUP BY lower(from_email)
