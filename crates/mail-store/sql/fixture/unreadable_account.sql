-- An account whose endpoints are an empty object: no plan this build reads.
INSERT INTO account (id, address, incoming, outgoing, auth, created_at) VALUES (?, ?, '{}', '{}', '{}', 0)
