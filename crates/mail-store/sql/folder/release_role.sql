-- Whoever has the role stops having it, picked or not.
UPDATE folder SET role = NULL, role_picked = 0 WHERE account = ? AND role = ?
