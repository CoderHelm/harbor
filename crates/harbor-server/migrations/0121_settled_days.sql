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

COMMENT ON COLUMN billing.missed_days.change_id IS 'what is owed once: the change that led to it. Days that were given back before the club returned to its old system: the billed days';
