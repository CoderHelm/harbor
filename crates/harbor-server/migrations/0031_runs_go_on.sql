-- How often a run was begun without getting any further. A row of its own, because whoever bills
-- a payer holds the run itself.
CREATE TABLE billing.run_work (
  run_id     uuid PRIMARY KEY REFERENCES billing.run (id),
  tries      int NOT NULL CHECK (tries >= 0),
  -- how many payers were left when it was last begun
  waiting    int NOT NULL CHECK (waiting >= 0),
  updated_at timestamptz NOT NULL DEFAULT now()
);

-- how often something went wrong at this payer
ALTER TABLE billing.run_item ADD COLUMN tries int NOT NULL DEFAULT 0;
