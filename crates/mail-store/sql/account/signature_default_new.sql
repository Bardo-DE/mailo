SELECT id, identity, name, body_html, body_text, for_new, for_replies
FROM signature
WHERE identity = ? AND for_new = 1
