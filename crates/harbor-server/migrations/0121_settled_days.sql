-- A bill by hand records its days as the bill of a run does, so the same corrections apply to them, and what a person settles is
-- exactly the days on that bill or the days they let go.

-- Harbor never bills days a membership came over as already paid for. Days before the last billed one are taken only while a person
-- bills exactly these by hand.
CREATE OR REPLACE FUNCTION billing.not_billed_before() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM memberships.membership WHERE id = NEW.membership_id AND billed_through >= NEW.first_day)
      AND NOT EXISTS (SELECT 1 FROM billing.missed_days WHERE membership_id = NEW.membership_id AND addon_id IS NULL AND change_id IS NULL AND how = 'billed'
        AND settled_at = now() AND first_day = NEW.first_day AND last_day = NEW.last_day) THEN
    RAISE EXCEPTION 'membership % is billed for % already', NEW.membership_id, NEW.first_day;
  END IF;
  RETURN NEW;
END $$;

-- What a person billed by hand or let go is never billed by a run as well.
CREATE OR REPLACE FUNCTION billing.not_settled_by_hand() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM billing.missed_days WHERE membership_id = NEW.membership_id AND settled_at IS NOT NULL AND change_id IS NULL AND addon_id IS NOT DISTINCT FROM NEW.addon_id
      AND daterange(first_day, last_day, '[]') && daterange(NEW.first_day, NEW.last_day, '[]')
      AND NOT (how = 'billed' AND settled_at = now() AND first_day = NEW.first_day AND last_day = NEW.last_day)) THEN
    RAISE EXCEPTION 'somebody has decided about the days of membership % from %', NEW.membership_id, NEW.first_day;
  END IF;
  RETURN NEW;
END $$;

-- When a club goes back to its old system, days that Harbor billed, gave back and is owed again wait here for a person. They stand on
-- a bill already, so nobody bills them a second time: a person only says what became of them.
ALTER TABLE billing.missed_days ADD COLUMN given_back uuid, ADD COLUMN extra jsonb,
  ADD CONSTRAINT missed_given_back_not_billed CHECK (given_back IS NULL OR how IS DISTINCT FROM 'billed'),
  DROP CONSTRAINT missed_once,
  -- Every row without days given back, by the rule it always had.
  ADD CONSTRAINT missed_once EXCLUDE USING gist (membership_id WITH =, (coalesce(addon_id, change_id, membership_id)) WITH =,
    ((change_id IS NOT NULL)::int) WITH =, daterange(first_day, last_day, '[]') WITH &&) WHERE (given_back IS NULL),
  -- Every row but those a person billed. So days given back may lie only on days that a person once billed by hand, and on no others.
  -- The program from before writes no days given back, so for its rows alone nothing is looser. The table is locked while its rows are
  -- checked. It has one for each month that somebody had to decide about, so that is short.
  ADD CONSTRAINT missed_given_back_once EXCLUDE USING gist (membership_id WITH =, (coalesce(addon_id, change_id, membership_id)) WITH =,
    ((change_id IS NOT NULL)::int) WITH =, daterange(first_day, last_day, '[]') WITH &&) WHERE (given_back IS NOT NULL OR how IS DISTINCT FROM 'billed');
COMMENT ON COLUMN billing.missed_days.given_back IS 'the billed days these are part of, when they were given back and are owed again';
COMMENT ON COLUMN billing.missed_days.extra IS 'the extra as it was when the club went back to its old system. The membership does not have it any more';

ALTER TABLE billing.billed_days DROP CONSTRAINT billed_once;
