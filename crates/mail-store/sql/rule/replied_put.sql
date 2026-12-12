INSERT INTO rule_replied (rule, sender, replied_at) VALUES (?, ?, ?)
ON CONFLICT (rule, sender) DO UPDATE SET replied_at = excluded.replied_at
