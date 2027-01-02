-- Harbor's first bill moves the last billed day of a membership, so that bill keeps the day another system had billed until then. Without
-- it nobody could tell the days that were billed there from those that nobody billed.
ALTER TABLE billing.billed_days ADD COLUMN there_until date;
COMMENT ON COLUMN billing.billed_days.there_until IS 'the last day another system had billed when Harbor billed these days. Empty when Harbor itself was the last, or when nothing said it';

-- The database writes it down, so that it is there whatever program makes the bill. A file can name a later day only while Harbor does
-- not charge the membership, and then no billed days end on it.
CREATE FUNCTION billing.keeps_there_until() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  SELECT m.billed_through INTO NEW.there_until FROM memberships.membership m WHERE m.id = NEW.membership_id
    AND (NOT EXISTS (SELECT 1 FROM billing.billed_days WHERE membership_id = m.id AND addon_id IS NULL AND billed_by = 'harbor')
      OR NOT EXISTS (SELECT 1 FROM billing.billed_days WHERE membership_id = m.id AND addon_id IS NULL AND last_day = m.billed_through));
  RETURN NEW;
END $$;
CREATE TRIGGER keeps_there_until BEFORE INSERT ON billing.billed_days FOR EACH ROW WHEN (NEW.billed_by = 'harbor' AND NEW.addon_id IS NULL)
  EXECUTE FUNCTION billing.keeps_there_until();
