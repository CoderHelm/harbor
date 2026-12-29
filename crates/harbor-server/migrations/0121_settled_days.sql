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

-- Whole months of a plan that were billed by hand before this, on one line without tax that names nothing but these days. Of the
-- others the bill does not say everything it takes to correct them, and they stay settled as they are.
CREATE TEMP TABLE taken_over ON COMMIT DROP AS
SELECT d.id, d.membership_id, d.first_day, d.last_day, d.club_id, l.id AS line_id, l.net_minor, l.tax_category, l.plan_id, i.id AS invoice_id, i.created_at, p.name AS plan
FROM billing.missed_days d
  JOIN billing.invoice_line l ON l.once_key LIKE 'missed:' || d.id || ':%' JOIN billing.invoice i ON i.id = l.invoice_id AND i.kind = 'invoice' JOIN catalog.plan p ON p.id = l.plan_id
WHERE d.how = 'billed' AND d.addon_id IS NULL AND d.change_id IS NULL AND l.membership_id = d.membership_id AND l.billed_days_id IS NULL AND l.net_minor > 0 AND l.tax_minor = 0
  AND extract(day FROM d.first_day) = 1 AND d.last_day = (d.first_day + interval '1 month')::date - 1
  AND l.detail = to_char(d.first_day, 'Mon FMDD, YYYY') || ' to ' || to_char(d.last_day, 'Mon FMDD, YYYY')
  AND (SELECT count(*) FROM billing.invoice_line o WHERE o.once_key LIKE 'missed:' || d.id || ':%') = 1
  AND NOT EXISTS (SELECT 1 FROM billing.billed_days b WHERE b.membership_id = d.membership_id AND b.addon_id IS NULL AND daterange(b.first_day, b.last_day, '[]') && daterange(d.first_day, d.last_day, '[]'));

ALTER TABLE billing.billed_days DISABLE TRIGGER not_billed_before, DISABLE TRIGGER not_settled_by_hand, DISABLE TRIGGER only_the_owner_bills;
INSERT INTO billing.billed_days (id, membership_id, first_day, last_day, billed_by, amount_minor, club_id, tax_rates, prices_include_tax, made_of, created_at)
SELECT t.id, t.membership_id, t.first_day, t.last_day, 'harbor', t.net_minor, t.club_id,
  jsonb_build_object(t.tax_category, coalesce((SELECT jsonb_agg(jsonb_build_array(x.name, x.rate_ppm) ORDER BY x.position) FROM billing.invoice_tax x WHERE x.invoice_id = t.invoice_id AND x.category = t.tax_category), '[]')),
  coalesce((SELECT s.prices_include_tax FROM billing.club_settings s WHERE s.club_id = t.club_id), false),
  jsonb_build_array(jsonb_build_object('from', t.first_day, 'to', t.last_day, 'what', 'priced', 'plan_id', t.plan_id, 'name', t.plan, 'whole_minor', t.net_minor, 'of_days', t.last_day - t.first_day + 1)),
  t.created_at
FROM taken_over t;
ALTER TABLE billing.billed_days ENABLE TRIGGER not_billed_before, ENABLE TRIGGER not_settled_by_hand, ENABLE TRIGGER only_the_owner_bills;

ALTER TABLE billing.invoice_line DISABLE TRIGGER invoice_line_kept;
UPDATE billing.invoice_line l SET billed_days_id = t.id FROM taken_over t WHERE l.id = t.line_id;
ALTER TABLE billing.invoice_line ENABLE TRIGGER invoice_line_kept;

DO $$ DECLARE taken bigint; other bigint; BEGIN
  SELECT count(*) INTO taken FROM taken_over;
  SELECT count(*) INTO other FROM billing.missed_days d WHERE how = 'billed' AND change_id IS NULL AND NOT EXISTS (SELECT 1 FROM taken_over WHERE id = d.id);
  IF taken + other > 0 THEN
    RAISE NOTICE 'months billed by hand: % can be corrected from now on, % stay as they are', taken, other;
  END IF;
END $$;
