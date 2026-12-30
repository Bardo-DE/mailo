SELECT path, role FROM folder WHERE account = ? AND role IS NOT NULL AND listed = 1 ORDER BY path
