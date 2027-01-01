-- Another system billed the first days of a month, or of a year that is paid at once, and somebody pays a fixed amount of it. Harbor
-- cannot know how much of that amount was on the bill there, so it bills the rest only once a person has said so.
CREATE TABLE billing.billed_in_part (
  id             uuid PRIMARY KEY,
  membership_id  uuid NOT NULL REFERENCES memberships.membership (id),
  account_id     uuid NOT NULL REFERENCES billing.account (id),
  -- the first day of the month or year
  period_start   date NOT NULL,
  -- the last of its days that the other system billed
  until          date NOT NULL CHECK (until >= period_start),
  -- the fixed amount, and how much of it was billed there for all days up to then
  of_minor       bigint NOT NULL CHECK (of_minor > 0),
  amount_minor   bigint NOT NULL CHECK (amount_minor BETWEEN 0 AND of_minor),
  reason         text NOT NULL,
  said_by        jsonb NOT NULL,
  said_at        timestamptz NOT NULL DEFAULT now(),
  UNIQUE (membership_id, account_id, period_start, until)
);
CREATE INDEX billed_in_part_account ON billing.billed_in_part (account_id);
CREATE TRIGGER billed_in_part_kept BEFORE UPDATE OR DELETE ON billing.billed_in_part FOR EACH ROW EXECUTE FUNCTION platform.only_added_to();

-- The last of these days of the plan that another system billed, as far as it is known. Empty when it billed none of them.
CREATE FUNCTION billing.there_until(membership uuid, first date, last date) RETURNS date LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN (SELECT max(least(d.day, last)) FROM (
      SELECT b.last_day AS day FROM billing.billed_days b WHERE b.membership_id = membership AND b.addon_id IS NULL AND b.billed_by <> 'harbor' AND b.first_day <= last
      UNION ALL SELECT b.there_until FROM billing.billed_days b WHERE b.membership_id = membership AND b.addon_id IS NULL AND b.there_until IS NOT NULL
      UNION ALL SELECT x.billed_through FROM memberships.membership x WHERE x.id = membership
        AND NOT EXISTS (SELECT 1 FROM billing.billed_days b WHERE b.membership_id = membership AND b.addon_id IS NULL AND b.billed_by = 'harbor')) d
    WHERE d.day >= greatest(first, (SELECT m.starts_on FROM memberships.membership m WHERE m.id = membership)));
END $$;

-- Who pays a fixed amount from a day on, while nobody has said how much of it was billed elsewhere for the days of the period up to
-- another one. Whoever began to pay a part only after that day had no bill there. A person or a company is the same payer with each of
-- their accounts. A part in other money than the membership is not billed, so nobody asks about it.
CREATE FUNCTION billing.not_said(membership uuid, period_start date, until date, day date) RETURNS TABLE (account_id uuid, of_minor bigint) LANGUAGE plpgsql STABLE AS $$
#variable_conflict use_column
BEGIN
  RETURN QUERY SELECT s.account_id, s.amount_minor FROM billing.split s JOIN billing.account o ON o.id = s.account_id
      JOIN memberships.membership m ON m.id = s.membership_id JOIN billing.account own ON own.id = m.account_id AND own.currency = o.currency
    WHERE s.membership_id = not_said.membership AND s.amount_minor > 0 AND s.starts_on <= not_said.day AND (s.ends_on IS NULL OR s.ends_on >= not_said.day)
      AND EXISTS (SELECT 1 FROM billing.split b JOIN billing.account a ON a.id = b.account_id
        WHERE b.membership_id = s.membership_id AND (a.id = o.id OR a.person_id = o.person_id OR a.company_id = o.company_id) AND b.starts_on <= not_said.until)
      AND NOT EXISTS (SELECT 1 FROM billing.billed_in_part p JOIN billing.account a ON a.id = p.account_id
        WHERE p.membership_id = s.membership_id AND (a.id = o.id OR a.person_id = o.person_id OR a.company_id = o.company_id) AND p.period_start = not_said.period_start AND p.until >= not_said.until)
    ORDER BY s.created_at, s.id;
END $$;

-- The first day of the month or year that billed days are a part of.
ALTER TABLE billing.billed_days ADD COLUMN period_start date;

-- Whoever bills asks before. The database refuses it all the same, also to the release before this one, which does not say when the
-- period began.
CREATE FUNCTION billing.part_is_said() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  begins date := NEW.period_start;
  there date;
BEGIN
  IF NOT EXISTS (SELECT 1 FROM billing.split s WHERE s.membership_id = NEW.membership_id AND s.amount_minor > 0) THEN
    RETURN NEW;
  END IF;
  IF begins IS NULL THEN
    SELECT CASE p.billing_cadence WHEN 'monthly' THEN date_trunc('month', NEW.first_day::timestamp)::date
        WHEN 'yearly' THEN (m.starts_on + make_interval(years => extract(year FROM age(NEW.first_day, m.starts_on))::int))::date ELSE NEW.first_day END
      INTO begins FROM memberships.membership m JOIN catalog.plan p ON p.id = m.plan_id WHERE m.id = NEW.membership_id;
  END IF;
  IF begins < NEW.first_day THEN
    there := billing.there_until(NEW.membership_id, begins, NEW.first_day - 1);
    IF there IS NOT NULL AND EXISTS (SELECT 1 FROM billing.not_said(NEW.membership_id, begins, there, NEW.first_day)) THEN
      RAISE EXCEPTION 'somebody has to say first how much of a fixed amount was billed for the days of membership % before %', NEW.membership_id, NEW.first_day;
    END IF;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER part_is_said BEFORE INSERT ON billing.billed_days FOR EACH ROW WHEN (NEW.billed_by = 'harbor' AND NEW.addon_id IS NULL AND NEW.amount_minor <> 0)
  EXECUTE FUNCTION billing.part_is_said();

-- The memberships of a payer that wait for such an answer. None of the amounts of the run has them.
ALTER TABLE billing.run_item ADD COLUMN in_part uuid[] NOT NULL DEFAULT '{}';
