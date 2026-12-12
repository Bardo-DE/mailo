SELECT id, thread, role, raw IS NULL AS headers_only FROM message WHERE account = ? AND key_synthetic = ?
