-- On no day do the shares of a membership come to more than the whole, and one payer at most has the rest.
-- 1000000 is the share of whoever pays what the others leave. A fixed amount is held against the price
-- by each bill, since the price can change after it was agreed.
CREATE FUNCTION billing.shares_fit() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE full_on date;
BEGIN
  -- The membership is held by shared_one_way, so two people who each add one take turns. The sum only grows
  -- on a day when a part begins.
  SELECT min(d.day) INTO full_on
  FROM (SELECT greatest(s.starts_on, NEW.starts_on) AS day FROM billing.split s
        WHERE s.membership_id = NEW.membership_id AND daterange(s.starts_on, s.ends_on, '[]') && daterange(NEW.starts_on, NEW.ends_on, '[]')) d
  WHERE (SELECT coalesce(sum(p.share_ppm) FILTER (WHERE p.share_ppm < 1000000), 0) > 1000000 OR count(*) FILTER (WHERE p.share_ppm = 1000000) > 1
         FROM billing.split p WHERE p.membership_id = NEW.membership_id AND daterange(p.starts_on, p.ends_on, '[]') @> d.day);
  IF full_on IS NOT NULL THEN
    RAISE EXCEPTION 'the shares of membership % come to more than the whole on %', NEW.membership_id, full_on USING ERRCODE = 'check_violation', CONSTRAINT = 'shares_fit';
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER shares_fit AFTER INSERT OR UPDATE ON billing.split FOR EACH ROW EXECUTE FUNCTION billing.shares_fit();
