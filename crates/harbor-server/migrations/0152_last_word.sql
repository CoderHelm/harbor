-- The last billed day that the files of another system gave for each membership, whether Harbor followed them or not. When days come
-- to light later that nobody billed, this says whether those files called them paid.
CREATE TABLE billing.last_word (
  membership_id  uuid NOT NULL REFERENCES memberships.membership (id) ON DELETE CASCADE,
  source         text NOT NULL CHECK (source <> 'harbor'),
  -- empty when the files gave none
  paid_to        date,
  -- the import that gave this day first
  batch_id       uuid REFERENCES platform.import_batch (id) ON DELETE SET NULL,
  said_at        timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (membership_id, source)
);
CREATE INDEX last_word_batch ON billing.last_word (batch_id);
