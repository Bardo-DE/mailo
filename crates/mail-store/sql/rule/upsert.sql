INSERT INTO rule (id, account, name, position, state, filter, actions, after, made_at, reply_days)
VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
ON CONFLICT (id) DO UPDATE SET
  account = excluded.account, name = excluded.name, position = excluded.position,
  state = excluded.state, filter = excluded.filter, actions = excluded.actions,
  after = excluded.after, made_at = excluded.made_at, reply_days = excluded.reply_days
