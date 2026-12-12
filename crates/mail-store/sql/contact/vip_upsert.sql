INSERT INTO vip (address, name) VALUES (?, ?)
ON CONFLICT (address) DO UPDATE SET name = coalesce(excluded.name, vip.name)
