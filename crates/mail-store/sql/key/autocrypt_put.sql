INSERT INTO autocrypt_peer (address, last_seen, autocrypt_timestamp, key, prefer_encrypt, gossip_timestamp, gossip_key)
VALUES (
  ?1, ?2, ?3,
  (SELECT fingerprint FROM pgp_key WHERE fingerprint = ?4),
  ?5, ?6,
  (SELECT fingerprint FROM pgp_key WHERE fingerprint = ?7)
)
ON CONFLICT (address) DO UPDATE SET
  last_seen = excluded.last_seen,
  autocrypt_timestamp = excluded.autocrypt_timestamp,
  key = excluded.key,
  prefer_encrypt = excluded.prefer_encrypt,
  gossip_timestamp = excluded.gossip_timestamp,
  gossip_key = excluded.gossip_key
