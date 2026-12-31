-- What a plan brings in a month, and who has no way to pay, by the same rule as every other page: memberships.price_on.
-- A price for a while is what it differs by from the usual one, and one that came with an import can change on a day.
CREATE OR REPLACE FUNCTION catalog.count_plans(plans uuid[], today date) RETURNS TABLE (plan_id uuid, club_id uuid, currency char(3), members bigint, month_minor bigint) LANGUAGE sql STABLE AS $$
  SELECT m.plan_id, m.club_id, coalesce(l.currency, c.currency), count(*),
    round(coalesce(sum(coalesce(whole.amount_minor, coalesce(dated.amount_minor, l.amount_minor) + coalesce(apart.amount_minor, 0))) FILTER (WHERE m.state = 'active'), 0)
      / CASE p.billing_cadence WHEN 'yearly' THEN 12 ELSE 1 END * (p.billing_cadence <> 'once')::int)::bigint
  FROM (
    SELECT x.id, x.plan_id, x.club_id, x.state, greatest(x.starts_on, least($2, x.ends_on)) AS day, s.membership_id IS NULL AS as_brought
    FROM memberships.membership x LEFT JOIN memberships.membership_start s ON s.membership_id = x.id
    WHERE x.plan_id = ANY ($1) AND x.state IN ('active', 'frozen')) m
  JOIN catalog.plan p ON p.id = m.plan_id JOIN platform.club c ON c.id = m.club_id
  LEFT JOIN memberships.membership_price_line l ON l.membership_id = m.id AND NOT l.for_a_while AND l.starts_on <= m.day
    AND CASE WHEN m.as_brought THEN l.reason = 'imported' ELSE l.ends_on IS NULL OR l.ends_on >= m.day END
  LEFT JOIN memberships.membership_price_line apart ON NOT m.as_brought AND apart.membership_id = m.id AND apart.for_a_while AND apart.starts_on <= m.day
    AND (apart.ends_on IS NULL OR apart.ends_on >= m.day)
  LEFT JOIN (SELECT b.membership_id, b.amount_minor, b.starts_on, lead(b.starts_on) OVER (PARTITION BY b.membership_id ORDER BY b.starts_on) AS next_on
    FROM memberships.brought_price b WHERE b.ends_on IS NULL) dated
    ON m.as_brought AND dated.membership_id = m.id AND dated.starts_on <= m.day AND (dated.next_on IS NULL OR dated.next_on > m.day)
  LEFT JOIN memberships.brought_price whole ON m.as_brought AND whole.membership_id = m.id AND whole.starts_on <= m.day AND whole.ends_on >= m.day
  GROUP BY m.plan_id, m.club_id, 3, p.billing_cadence
$$;

-- The marks go first. A change that is not seen yet leaves its own, which stays for the next time.
CREATE OR REPLACE FUNCTION catalog.keep_plan_counts(today date) RETURNS void LANGUAGE plpgsql AS $$
DECLARE again uuid[];
BEGIN
  PERFORM pg_advisory_xact_lock(hashtextextended('plan counts', 0));
  WITH gone AS (DELETE FROM catalog.plan_stale RETURNING plan_id)
    SELECT array_agg(DISTINCT x.id) INTO again FROM (SELECT plan_id FROM gone
      UNION SELECT p.id FROM catalog.plan p LEFT JOIN catalog.plan_counted c ON c.plan_id = p.id WHERE c.until IS NULL OR c.until < today) x (id);
  IF again IS NULL THEN RETURN; END IF;
  DELETE FROM catalog.plan_count WHERE plan_id = ANY (again);
  INSERT INTO catalog.plan_count SELECT * FROM catalog.count_plans(again, today);
  INSERT INTO catalog.plan_counted (plan_id, until)
    SELECT p.id, coalesce((SELECT min(least(CASE WHEN l.starts_on > today THEN l.starts_on - 1 END, CASE WHEN l.ends_on >= today THEN l.ends_on END))
      FROM memberships.membership m JOIN LATERAL (
        SELECT starts_on, ends_on FROM memberships.membership_price_line WHERE membership_id = m.id AND (starts_on > today OR ends_on >= today)
        UNION ALL SELECT starts_on, ends_on FROM memberships.brought_price WHERE membership_id = m.id AND (starts_on > today OR ends_on >= today)) l ON true
      WHERE m.plan_id = p.id AND m.state IN ('active', 'frozen')), 'infinity') FROM catalog.plan p WHERE p.id = ANY (again)
    ON CONFLICT (plan_id) DO UPDATE SET until = excluded.until;
END $$;
CREATE TRIGGER plan_changed AFTER INSERT OR UPDATE OR DELETE ON memberships.brought_price FOR EACH ROW EXECUTE FUNCTION catalog.plan_changed();
-- From then on it goes by its own prices and no longer by those it came with.
CREATE TRIGGER plan_changed AFTER INSERT OR DELETE ON memberships.membership_start FOR EACH ROW EXECUTE FUNCTION catalog.plan_changed();

-- Whether anything is or will be paid for a membership, on whatever day. The list holds it, so it cannot ask what day it is.
CREATE FUNCTION memberships.ever_costs(membership uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM memberships.membership_price_line l WHERE l.membership_id = $1 AND l.amount_minor > 0)
    OR EXISTS (SELECT 1 FROM memberships.brought_price b WHERE b.membership_id = $1 AND b.amount_minor > 0
      AND NOT EXISTS (SELECT 1 FROM memberships.membership_start s WHERE s.membership_id = $1))
    OR EXISTS (SELECT 1 FROM memberships.membership_change c WHERE c.membership_id = $1 AND c.state = 'scheduled' AND (c.details ->> 'amount_minor')::bigint > 0)
    OR EXISTS (SELECT 1 FROM memberships.membership_addon a WHERE a.membership_id = $1 AND a.amount_minor > 0 AND a.cadence <> 'once')
$$;
CREATE OR REPLACE VIEW people.to_list AS
  SELECT p.id, lower(p.last_name) AS last_name, lower(p.first_name) AS first_name,
    -- A number is found with and without what stands between its digits.
    lower(concat_ws(' ', p.first_name, p.last_name, p.preferred_name,
      (SELECT string_agg(value, ' ' ORDER BY value) FROM people.person_contact WHERE person_id = p.id AND ended_at IS NULL),
      (SELECT string_agg(concat_ws(' ', value, nullif(translate(value, ' -./()', ''), value)), ' ' ORDER BY value) FROM people.person_external_ref WHERE person_id = p.id))) AS words,
    coalesce((SELECT min(lower(value)) FROM people.person_external_ref WHERE person_id = p.id), '') AS number,
    p.home_club_id,
    ARRAY(SELECT p.home_club_id WHERE p.home_club_id IS NOT NULL UNION SELECT club_id FROM billing.account WHERE person_id = p.id
      UNION SELECT m.club_id FROM memberships.membership_person o JOIN memberships.membership m ON m.id = o.membership_id WHERE o.person_id = p.id ORDER BY 1) AS clubs,
    CASE WHEN best.state = 'pending' THEN 'starts' ELSE coalesce(best.state, 'none') END AS state, best.ends_on,
    ARRAY(SELECT DISTINCT m.plan_id FROM memberships.membership_person o JOIN memberships.membership m ON m.id = o.membership_id
      WHERE o.person_id = p.id AND m.state <> 'ended' ORDER BY 1) AS plan_ids,
    EXISTS (SELECT 1 FROM memberships.membership_person o JOIN memberships.membership m ON m.id = o.membership_id
      WHERE o.person_id = p.id AND m.state <> 'ended' AND o.ends_on IS NOT NULL) AS leaves_one,
    ARRAY(SELECT DISTINCT company_id FROM people.company_employee WHERE person_id = p.id AND left_on IS NULL ORDER BY 1) AS company_ids,
    (SELECT CASE WHEN bool_or(a.collect = 'invoice') THEN 'invoice' WHEN bool_or(w.kind = 'card') THEN 'card' WHEN bool_or(w.kind = 'bank') THEN 'bank' WHEN count(*) > 0 THEN 'none' END
      FROM billing.account a LEFT JOIN billing.payment_method w ON w.account_id = a.id AND w.is_default WHERE a.person_id = p.id AND a.merged_into IS NULL) AS way_to_pay,
    EXISTS (SELECT 1 FROM billing.account a JOIN memberships.membership m ON m.account_id = a.id AND m.state = 'active' JOIN catalog.plan l ON l.id = m.plan_id AND l.billing_cadence <> 'once'
      WHERE a.person_id = p.id AND NOT EXISTS (SELECT 1 FROM billing.payment_method WHERE account_id = a.id AND is_default)
        AND memberships.ever_costs(m.id)) AS lacks_way,
    EXISTS (SELECT 1 FROM billing.account a JOIN memberships.membership m ON m.account_id = a.id AND m.state IN ('active', 'frozen')
      WHERE a.person_id = p.id AND NOT EXISTS (SELECT 1 FROM memberships.membership_person WHERE membership_id = m.id)) AS pays_for_nobody,
    CASE WHEN p.status <> 'active' THEN 'infinity' ELSE coalesce((SELECT max(coalesce(ends_on, 'infinity')) FROM people.relationship WHERE to_person_id = p.id AND 'sign_for' = ANY (rights)), '-infinity') END AS signed_until,
    coalesce(p.joined_on, '-infinity') AS joined_on, coalesce(p.birth_date, 'infinity') AS born_on
  FROM people.person p LEFT JOIN LATERAL (
      SELECT m.state, m.ends_on FROM memberships.membership_person o JOIN memberships.membership m ON m.id = o.membership_id WHERE o.person_id = p.id
      ORDER BY array_position(ARRAY['active', 'frozen', 'pending', 'ended'], m.state), m.starts_on DESC, m.id LIMIT 1) best ON true
  WHERE p.merged_into IS NULL;
CREATE TRIGGER touch AFTER INSERT OR UPDATE OR DELETE ON memberships.brought_price FOR EACH ROW EXECUTE FUNCTION people.touch('none', 'payer');
CREATE TRIGGER touch AFTER INSERT OR UPDATE OR DELETE ON memberships.membership_change FOR EACH ROW EXECUTE FUNCTION people.touch('none', 'payer');
CREATE TRIGGER touch AFTER INSERT OR UPDATE OR DELETE ON memberships.membership_addon FOR EACH ROW EXECUTE FUNCTION people.touch('none', 'payer');
CREATE TRIGGER touch AFTER INSERT OR DELETE ON memberships.membership_start FOR EACH ROW EXECUTE FUNCTION people.touch('none', 'payer');

SELECT people.list_again(ARRAY(SELECT DISTINCT a.person_id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id JOIN people.listed l ON l.id = a.person_id AND NOT l.lacks_way
  WHERE m.state = 'active' AND memberships.ever_costs(m.id) AND NOT EXISTS (SELECT 1 FROM memberships.membership_price_line x WHERE x.membership_id = m.id AND x.amount_minor > 0)));
INSERT INTO catalog.plan_stale (plan_id) SELECT id FROM catalog.plan;
SELECT catalog.keep_plan_counts(platform.today(NULL));

-- A billed day stays also while Harbor waits with charging, or it would be billed again once the wait is over.
CREATE OR REPLACE FUNCTION memberships.keep_billed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM billing.account a WHERE a.id = OLD.account_id AND platform.billed_by_harbor(OLD.club_id, a.person_id)
      OR a.id = NEW.account_id AND platform.billed_by_harbor(NEW.club_id, a.person_id)) THEN
    RAISE EXCEPTION 'membership % is billed up to %', OLD.id, OLD.billed_through USING ERRCODE = 'check_violation', CONSTRAINT = 'billed_days_stay';
  END IF;
  RETURN NEW;
END $$;
