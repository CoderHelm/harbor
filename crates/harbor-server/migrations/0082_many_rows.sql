-- Doing one thing to many rows is longer work too.
ALTER TABLE platform.long_job DROP CONSTRAINT long_job_kind_check;
ALTER TABLE platform.long_job ADD CONSTRAINT long_job_kind_check CHECK (kind IN ('export', 'bulk')), ADD COLUMN failed bigint NOT NULL DEFAULT 0;

-- The rows of it. Each is done once, and the ones that could not be done say why.
CREATE TABLE platform.long_job_row (
  job_id uuid NOT NULL REFERENCES platform.long_job (id) ON DELETE CASCADE,
  n      int NOT NULL,
  row_id uuid NOT NULL,
  name   text NOT NULL,
  state  text NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'done', 'failed')),
  why    text,
  PRIMARY KEY (job_id, n),
  UNIQUE (job_id, row_id),
  CHECK ((state = 'failed') = (why IS NOT NULL))
);
CREATE INDEX long_job_row_waits ON platform.long_job_row (job_id, n) WHERE state = 'waiting';
CREATE INDEX long_job_row_failed ON platform.long_job_row (job_id, n) WHERE state = 'failed';

-- What somebody was shown before doing something to many rows. Only that can be started, and only while it is still so.
CREATE TABLE platform.bulk_look (
  id         uuid PRIMARY KEY,
  made_by    uuid NOT NULL REFERENCES platform.staff_user (id),
  action     text NOT NULL,
  ask        jsonb NOT NULL,
  -- Every row that was chosen, and those it can be done to.
  chosen     uuid[] NOT NULL,
  can        uuid[] NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX bulk_look_old ON platform.bulk_look (created_at);
