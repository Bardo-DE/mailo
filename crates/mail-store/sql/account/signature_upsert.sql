INSERT INTO signature (id, identity, name, body_html, body_text, for_new, for_replies)
VALUES (?, ?, ?, ?, ?, ?, ?)
ON CONFLICT (id) DO UPDATE SET
  identity = excluded.identity,
  name = excluded.name,
  body_html = excluded.body_html,
  body_text = excluded.body_text,
  for_new = excluded.for_new,
  for_replies = excluded.for_replies
