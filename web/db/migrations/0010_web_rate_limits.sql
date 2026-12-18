-- Keyed digests only. Expired buckets can be reused atomically or deleted in batches.
CREATE TABLE web_rate_limits (
  bucket bytea PRIMARY KEY CHECK (octet_length(bucket) = 32),
  hits integer NOT NULL CHECK (hits > 0),
  expires_at timestamptz NOT NULL
);
CREATE INDEX web_rate_limits_expiry ON web_rate_limits (expires_at);
