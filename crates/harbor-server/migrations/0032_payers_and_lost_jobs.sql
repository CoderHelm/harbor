-- Somebody can say why the import and Harbor name other payers for one membership.
ALTER TABLE platform.move_reason DROP CONSTRAINT move_reason_about_check,
  ADD CONSTRAINT move_reason_about_check CHECK (about IN ('refused', 'billing', 'payer', 'gone', 'due', 'who_pays'));

-- Who pays for each membership by the last complete import of a system, in that system's own numbers. Files do not
-- change who pays at a club that Harbor runs, so this is held against Harbor before anybody is charged.
CREATE TABLE platform.payers_told (
  source          text NOT NULL,
  membership_key  text NOT NULL,
  -- null when the file does not say it clearly
  told            jsonb,
  PRIMARY KEY (source, membership_key)
);

-- How often a check or a load was begun again without coming any further, because its job was lost.
ALTER TABLE platform.import_batch ADD COLUMN taken_up smallint NOT NULL DEFAULT 0;
