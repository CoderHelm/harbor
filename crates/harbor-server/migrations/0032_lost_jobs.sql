-- How often a check or a load was begun again without coming any further, because its job was lost.
ALTER TABLE platform.import_batch ADD COLUMN taken_up smallint NOT NULL DEFAULT 0;
