INSERT INTO follow_up_held (draft, account, message_id, thread, due_at, set_at)
VALUES (?, ?, ?, ?, ?, ?)
ON CONFLICT (draft) DO UPDATE SET
  account = excluded.account, message_id = excluded.message_id, thread = excluded.thread,
  due_at = excluded.due_at, set_at = excluded.set_at
