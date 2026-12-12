SELECT address, last_seen, autocrypt_timestamp, key, prefer_encrypt, gossip_timestamp, gossip_key
FROM autocrypt_peer
WHERE address = ?
