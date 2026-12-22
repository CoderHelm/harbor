-- Files in another system's own shape: what they hold and how they are read.
ALTER TABLE platform.import_batch DROP CONSTRAINT import_batch_state_check;
ALTER TABLE platform.import_batch ADD CONSTRAINT import_batch_state_check
  CHECK (state IN ('receiving', 'checking', 'mapping', 'ready', 'loading', 'done', 'failed'));
-- the first rows of each table, to show on screen. Cleared with the files
ALTER TABLE platform.import_batch ADD COLUMN sketch jsonb;
-- what a person settled about the files. Holds no member data, and is offered again next time
ALTER TABLE platform.import_batch ADD COLUMN recipe jsonb;

-- Where the row is in the file that was sent, when Harbor's own files were made from it.
ALTER TABLE platform.import_problem ADD COLUMN their_file text;
ALTER TABLE platform.import_problem ADD COLUMN their_line bigint;
