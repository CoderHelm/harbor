-- The monthly billing run that starts by itself.

-- What a club decided about it. Without a row nobody has decided, and Harbor starts nothing. Not in billing.club_settings, which
-- the release before writes as well.
CREATE TABLE billing.by_itself (
  club_id       uuid PRIMARY KEY REFERENCES platform.club (id),
  -- on the club's own clock
  day           int NOT NULL DEFAULT 1 CHECK (day BETWEEN 1 AND 28),
  hour          int NOT NULL DEFAULT 6 CHECK (hour BETWEEN 0 AND 23),
  -- so far above last month, in percent, a run waits for a person
  limit_percent int NOT NULL DEFAULT 25 CHECK (limit_percent BETWEEN 1 AND 1000),
  -- a standing decision of a person
  bills         boolean NOT NULL,
  decided_by    jsonb NOT NULL,
  decided_at    timestamptz NOT NULL DEFAULT now(),
  -- the first day of the month to bill next
  month         date NOT NULL CHECK (extract(day FROM month) = 1),
  -- the hour for that month alone, when the club chose another day after its new hour had passed
  once_at       timestamptz,
  paused_by     jsonb,
  paused_at     timestamptz,
  -- why, when it was Harbor that paused it
  paused_why    text,
  -- a run that Harbor's files know and this database does not, because it was put back to an earlier state. A person has seen it
  -- once the pause is over
  unknown_run   uuid,
  -- when Harbor last looked at the payers a run set aside
  looked_at     timestamptz,
  version       int NOT NULL DEFAULT 1,
  updated_at    timestamptz NOT NULL DEFAULT now(),
  CHECK (NOT bills OR decided_by ->> 'kind' = 'staff'),
  CHECK ((paused_by IS NULL) = (paused_at IS NULL))
);

-- A run of the release before has none of this.
ALTER TABLE billing.run ADD COLUMN by_itself boolean NOT NULL DEFAULT false;
-- the run whose payers this one bills, because they were set aside
ALTER TABLE billing.run ADD COLUMN rest_of uuid REFERENCES billing.run (id);
ALTER TABLE billing.run ADD COLUMN due_at timestamptz;
-- why it did not start at its hour, a line for each reason
ALTER TABLE billing.run ADD COLUMN stopped text;
-- it started, and came to far less than last month
ALTER TABLE billing.run ADD COLUMN far_below text;
ALTER TABLE billing.run ADD COLUMN told_at timestamptz;
ALTER TABLE billing.run ADD COLUMN reminded_at timestamptz;

-- One a month for each club, whoever looks and however often.
CREATE UNIQUE INDEX run_by_itself ON billing.run (club_id, period_start) WHERE by_itself AND rest_of IS NULL AND started_at IS NOT NULL;
CREATE INDEX run_rest_of ON billing.run (rest_of) WHERE rest_of IS NOT NULL;
