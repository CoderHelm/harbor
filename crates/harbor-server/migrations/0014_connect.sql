-- The one key that may hand over files for a system, and do nothing else.
ALTER TABLE platform.feed ADD COLUMN key_id uuid REFERENCES platform.api_key (id);
