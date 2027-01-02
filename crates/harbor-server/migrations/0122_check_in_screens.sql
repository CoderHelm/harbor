-- What the front desk and the scan screens say, show and sound like. The row without a club is for all clubs, and a club without
-- a row follows it.
CREATE TABLE access.check_in_screens (
  id          uuid PRIMARY KEY,
  club_id     uuid UNIQUE NULLS NOT DISTINCT REFERENCES platform.club (id),
  -- empty once a club follows the settings for all clubs again
  settings    jsonb,
  version     int NOT NULL DEFAULT 1,
  updated_at  timestamptz NOT NULL DEFAULT now()
);
