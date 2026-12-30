SELECT change, taken, failures, again, retry_at, refusal, detail FROM server_owed
WHERE account = ? AND what = ?
