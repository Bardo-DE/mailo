SELECT path, role FROM folder WHERE account = ? AND role_picked = 1 AND role IS NOT NULL ORDER BY path
