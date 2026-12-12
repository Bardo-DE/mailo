SELECT id, account, name, hue, origin
FROM label
WHERE account = ?
ORDER BY name
