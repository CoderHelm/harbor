-- How often longer work was begun that has not come to its end: a price increase or an export. One that ends takes its row out.
CREATE TABLE platform.job_try (
  kind        text NOT NULL CHECK (kind IN ('price_increase', 'export')),
  job_id      uuid NOT NULL,
  tries       smallint NOT NULL DEFAULT 0,
  -- when it was begun last, or handed to a worker
  last_at     timestamptz NOT NULL DEFAULT now(),
  -- since when it waits for a person
  given_up_at timestamptz,
  reason      text,
  PRIMARY KEY (kind, job_id)
);

-- When it was asked for first, for a copy that is asked for again because the one before never came. Empty means when it was made.
-- A new column without a value changes no row, so this takes milliseconds at any size.
ALTER TABLE platform.export_person ADD COLUMN asked_at timestamptz;
