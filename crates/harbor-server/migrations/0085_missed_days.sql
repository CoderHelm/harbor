-- Days that cost something and were not billed when later days of the same membership were. A run looks one month back at
-- most, so no run bills these. They wait here until a person bills them or decides not to.
CREATE TABLE billing.missed_days (
  id             uuid PRIMARY KEY,
  membership_id  uuid NOT NULL REFERENCES memberships.membership (id),
  -- an extra has days of its own. Null for the plan
  addon_id       uuid,
  -- something owed once, such as the price of leaving early, by the change that led to it
  change_id      uuid,
  club_id        uuid NOT NULL REFERENCES platform.club (id),
  first_day      date NOT NULL,
  last_day       date NOT NULL,
  found_at       timestamptz NOT NULL DEFAULT now(),
  settled_at     timestamptz,
  settled_by     jsonb,
  how            text CHECK (how IN ('billed', 'let_go')),
  reason         text,
  CHECK (last_day >= first_day),
  CHECK (num_nulls(settled_at, settled_by, how) IN (0, 3)),
  CHECK (how IS DISTINCT FROM 'let_go' OR reason <> ''),
  CONSTRAINT missed_once EXCLUDE USING gist (membership_id WITH =, (coalesce(addon_id, change_id, membership_id)) WITH =, daterange(first_day, last_day, '[]') WITH &&)
);
CREATE INDEX missed_days_open ON billing.missed_days (club_id) WHERE settled_at IS NULL;
CREATE INDEX run_item_held ON billing.run_item (run_id) WHERE state = 'held';

CREATE TRIGGER missed_days_kept BEFORE UPDATE OR DELETE ON billing.missed_days FOR EACH ROW WHEN (OLD.settled_at IS NOT NULL)
  EXECUTE FUNCTION platform.only_added_to();

-- What a person billed by hand or let go is never billed by a run as well.
CREATE FUNCTION billing.not_settled_by_hand() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM billing.missed_days WHERE membership_id = NEW.membership_id AND settled_at IS NOT NULL AND change_id IS NULL AND addon_id IS NOT DISTINCT FROM NEW.addon_id
      AND daterange(first_day, last_day, '[]') && daterange(NEW.first_day, NEW.last_day, '[]')) THEN
    RAISE EXCEPTION 'somebody has decided about the days of membership % from %', NEW.membership_id, NEW.first_day;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER not_settled_by_hand BEFORE INSERT ON billing.billed_days FOR EACH ROW WHEN (NEW.billed_by = 'harbor') EXECUTE FUNCTION billing.not_settled_by_hand();

-- What was missed before this. Only between two bills of Harbor, since nobody can say what another system billed.
INSERT INTO billing.missed_days (id, membership_id, club_id, first_day, last_day)
SELECT gen_random_uuid(), x.membership_id, x.club_id, x.first_day, x.last_day FROM (
  SELECT h.membership_id, h.club_id, greatest(h.first_day, g.month::date, coalesce(billing.harbor_from(h.membership_id), '-infinity')) AS first_day,
    least(h.last_day, (g.month + interval '1 month')::date - 1) AS last_day
  FROM (
    SELECT membership_id, club_id, last_day + 1 AS first_day, next_day - 1 AS last_day FROM (
      SELECT membership_id, club_id, billed_by, last_day, lead(first_day) OVER w AS next_day, lead(billed_by) OVER w AS next_by
      FROM billing.billed_days WHERE addon_id IS NULL WINDOW w AS (PARTITION BY membership_id ORDER BY first_day)) d
    WHERE billed_by = 'harbor' AND next_by = 'harbor' AND next_day > last_day + 1) h
  CROSS JOIN LATERAL generate_series(date_trunc('month', h.first_day::timestamp), h.last_day::timestamp, interval '1 month') g(month)) x
WHERE x.first_day <= x.last_day;
