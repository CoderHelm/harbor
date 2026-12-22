-- The one key that may hand over files for a system, and do nothing else.
ALTER TABLE platform.feed ADD COLUMN key_id uuid REFERENCES platform.api_key (id);

-- The other system said itself when its data was refreshed, and taken_at is that time. Without this,
-- taken_at is only when somebody read it, and the data may be older.
ALTER TABLE platform.import_batch ADD COLUMN refreshed boolean NOT NULL DEFAULT false CHECK (NOT refreshed OR taken_at IS NOT NULL);
