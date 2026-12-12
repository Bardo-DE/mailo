-- A new account, or the plan and capabilities of the one with this address. Its id and its
-- created_at stay as they were.
INSERT INTO account (id, address, incoming, outgoing, auth, caps, caps_at, created_at)
VALUES (?, ?, ?, ?, ?, ?, ?, ?)
ON CONFLICT (address) DO UPDATE SET
  incoming = excluded.incoming,
  outgoing = excluded.outgoing,
  auth = excluded.auth,
  caps = coalesce(excluded.caps, caps),
  caps_at = coalesce(excluded.caps_at, caps_at)
