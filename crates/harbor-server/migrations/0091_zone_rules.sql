-- One set of rules for the clocks of the world, for the program and the database. Nothing asks PostgreSQL for a time zone
-- by its name any more, because what it knows depends on when the server was last updated.

-- What the program brought, or a newer program that was taken back since. `offsets` are seconds from UTC: the first is
-- before every moment, and each of the others from its moment on.
CREATE TABLE platform.zone (
  name     text PRIMARY KEY,
  moments  timestamptz[] NOT NULL,
  offsets  int[] NOT NULL,
  -- the release of IANA it is from. Empty until the program has brought its rules
  release  text NOT NULL,
  CHECK (cardinality(offsets) = cardinality(moments) + 1)
);

ALTER TABLE platform.club ADD COLUMN zone_moments timestamptz[], ADD COLUMN zone_offsets int[];

-- What the clock on the wall of a club shows, given the two lists of the club. It is put into a query as it is, so it costs no call.
CREATE FUNCTION platform.local(at timestamptz, moments timestamptz[], offsets int[]) RETURNS timestamp LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
  SELECT (at AT TIME ZONE 'UTC') + make_interval(secs => offsets[width_bucket(at, moments) + 1])
$$;

-- The moment the clock on the wall shows this. A time the clock jumps over moves forward by the jump, and one it shows twice is the first.
CREATE FUNCTION platform.moment(at timestamp, moments timestamptz[], offsets int[]) RETURNS timestamptz LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
  SELECT CASE WHEN offsets[width_bucket((at - make_interval(secs => later)) AT TIME ZONE 'UTC', moments) + 1] = later
      AND offsets[width_bucket((at - make_interval(secs => sooner)) AT TIME ZONE 'UTC', moments) + 1] <> sooner
    THEN (at - make_interval(secs => later)) AT TIME ZONE 'UTC' ELSE (at - make_interval(secs => sooner)) AT TIME ZONE 'UTC' END
  FROM (SELECT offsets[width_bucket((at - interval '1 day') AT TIME ZONE 'UTC', moments) + 1] AS sooner,
          offsets[width_bucket((at + interval '1 day') AT TIME ZONE 'UTC', moments) + 1] AS later) o
$$;

-- Before the program has brought its rules, a zone has the ones PostgreSQL knows. Afterwards a name that is not there is an error.
CREATE FUNCTION platform.zone_named(zone text) RETURNS platform.zone LANGUAGE plpgsql SECURITY DEFINER SET search_path TO 'pg_catalog', 'pg_temp' AS $$
DECLARE found platform.zone; at timestamptz := '1970-01-01T00:00:00Z'; low timestamptz; high timestamptz; middle timestamptz; was int; now_is int;
BEGIN
  SELECT * INTO found FROM platform.zone z WHERE z.name = zone;
  IF found.name IS NOT NULL THEN RETURN found; END IF;
  IF EXISTS (SELECT 1 FROM platform.zone WHERE release <> '') THEN
    RAISE EXCEPTION '% is not a time zone Harbor knows', zone USING ERRCODE = 'invalid_parameter_value';
  END IF;
  was := extract(epoch FROM (at AT TIME ZONE zone) - (at AT TIME ZONE 'UTC'));
  found := (zone, '{}', ARRAY[was], '');
  -- No zone ever changed twice within five days.
  WHILE at < '2061-01-01T00:00:00Z' LOOP
    low := at; high := at + interval '120 hours';
    at := high;
    now_is := extract(epoch FROM (high AT TIME ZONE zone) - (high AT TIME ZONE 'UTC'));
    CONTINUE WHEN now_is = was;
    WHILE high - low > interval '1 second' LOOP
      middle := low + make_interval(secs => floor(extract(epoch FROM high - low) / 2));
      IF extract(epoch FROM (middle AT TIME ZONE zone) - (middle AT TIME ZONE 'UTC')) = was THEN low := middle; ELSE high := middle; END IF;
    END LOOP;
    EXIT WHEN high >= '2061-01-01T00:00:00Z';
    found.moments := found.moments || high; found.offsets := found.offsets || now_is; was := now_is;
  END LOOP;
  INSERT INTO platform.zone SELECT found.* ON CONFLICT (name) DO NOTHING;
  RETURN found;
END $$;

-- Every club has the lists of its own zone beside it, also one that the release before this one adds.
CREATE FUNCTION platform.club_zone() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE its platform.zone := platform.zone_named(NEW.time_zone);
BEGIN
  NEW.zone_moments := its.moments;
  NEW.zone_offsets := its.offsets;
  RETURN NEW;
END $$;
CREATE TRIGGER club_zone BEFORE INSERT OR UPDATE OF time_zone, zone_moments, zone_offsets ON platform.club FOR EACH ROW EXECUTE FUNCTION platform.club_zone();
UPDATE platform.club SET time_zone = time_zone;
ALTER TABLE platform.club ALTER COLUMN zone_moments SET NOT NULL, ALTER COLUMN zone_offsets SET NOT NULL;

-- New rules for a club do the same as another zone does.
CREATE TRIGGER report_rules_changed AFTER UPDATE ON platform.club FOR EACH ROW
  WHEN (OLD.time_zone = NEW.time_zone AND (OLD.zone_moments, OLD.zone_offsets) IS DISTINCT FROM (NEW.zone_moments, NEW.zone_offsets)) EXECUTE FUNCTION platform.report_all_changed();
CREATE TRIGGER owing_zone_changed AFTER UPDATE ON platform.club FOR EACH ROW
  WHEN (OLD.time_zone = NEW.time_zone AND (OLD.zone_moments, OLD.zone_offsets) IS DISTINCT FROM (NEW.zone_moments, NEW.zone_offsets)) EXECUTE FUNCTION billing.owing_rules_changed();

-- The first day Harbor bills is written down when it is said that Harbor charges, and never moves afterwards. What was said
-- before this step keeps the day it had.
ALTER TABLE platform.run_by ADD COLUMN charge_day date;
ALTER TABLE platform.person_here ADD COLUMN charge_day date;
UPDATE platform.run_by r SET charge_day = (r.charge_from AT TIME ZONE c.time_zone)::date FROM platform.club c WHERE c.id = r.club_id AND r.charge_from IS NOT NULL;
UPDATE platform.person_here h SET charge_day = (h.charge_from AT TIME ZONE c.time_zone)::date FROM platform.club c WHERE c.id = h.club_id AND h.charge_from IS NOT NULL;
CREATE FUNCTION platform.first_day_charged() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'UPDATE' AND NEW.charge_from IS NOT DISTINCT FROM OLD.charge_from THEN
    NEW.charge_day := OLD.charge_day;
  ELSIF TG_OP = 'UPDATE' OR NEW.charge_day IS NULL THEN
    NEW.charge_day := (SELECT platform.local(NEW.charge_from, c.zone_moments, c.zone_offsets)::date FROM platform.club c WHERE c.id = NEW.club_id);
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER first_day_charged BEFORE INSERT OR UPDATE ON platform.run_by FOR EACH ROW EXECUTE FUNCTION platform.first_day_charged();
CREATE TRIGGER first_day_charged BEFORE INSERT OR UPDATE ON platform.person_here FOR EACH ROW EXECUTE FUNCTION platform.first_day_charged();
CREATE OR REPLACE FUNCTION billing.harbor_from(membership uuid) RETURNS date LANGUAGE sql STABLE AS $$
  SELECT CASE WHEN o.charge_day IS NULL THEN date '9999-12-31' ELSE least(o.charge_day, (
      SELECT min(split_part(r.key, ' ', 2)::date) FROM platform.move_reason r JOIN platform.move v ON v.id = r.move_id
      WHERE v.club_id = m.club_id AND r.about = 'due' AND r.ended_at IS NULL AND split_part(r.key, ' ', 1) = m.id::text)) END
  FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
    CROSS JOIN LATERAL (
      SELECT charge_day FROM (
        SELECT h.charge_day, 1 AS first FROM platform.person_here h WHERE h.person_id = a.person_id AND h.club_id = m.club_id AND h.ended_at IS NULL AND h.since IS NOT NULL
        UNION ALL SELECT r.charge_day, 2 FROM platform.run_by r WHERE r.club_id = m.club_id AND r.area = 'payments') x
      ORDER BY first LIMIT 1) o
  WHERE m.id = membership
$$;

-- The same functions and views as before, with the club's own lists.
CREATE OR REPLACE FUNCTION platform.today(at_club uuid) RETURNS date LANGUAGE sql STABLE AS $$
  SELECT coalesce(min(platform.local(now(), c.zone_moments, c.zone_offsets)::date), (now() AT TIME ZONE 'UTC')::date) FROM platform.club c WHERE at_club IS NULL OR c.id = at_club
$$;
CREATE OR REPLACE FUNCTION billing.today(club uuid) RETURNS date LANGUAGE sql STABLE AS $$
  SELECT platform.local(now(), c.zone_moments, c.zone_offsets)::date FROM platform.club c WHERE c.id = club
$$;
CREATE OR REPLACE FUNCTION people.at_clubs(who uuid, clubs uuid[]) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT clubs IS NULL
    OR EXISTS (SELECT 1 FROM people.person WHERE id = who AND home_club_id = ANY(clubs))
    OR EXISTS (SELECT 1 FROM billing.account WHERE person_id = who AND club_id = ANY(clubs))
    OR EXISTS (SELECT 1 FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
         WHERE mp.person_id = who AND (m.club_id = ANY(clubs)
           OR (m.state <> 'ended' AND (mp.ends_on IS NULL OR mp.ends_on >= (SELECT min(platform.local(now(), c.zone_moments, c.zone_offsets)::date) FROM platform.club c)) AND EXISTS (SELECT 1 FROM catalog.plan_reach r WHERE r.plan_id = m.plan_id AND (r.clubs = '{}' OR r.clubs && at_clubs.clubs)))))
$$;
CREATE OR REPLACE FUNCTION catalog.plan_becomes_a_version() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  terms jsonb := jsonb_strip_nulls(jsonb_build_object('name', nullif(btrim(NEW.name), ''), 'description', nullif(btrim(NEW.description), ''), 'billing_cadence', NEW.billing_cadence,
    'commitment_months', NEW.commitment_months, 'notice_days', NEW.notice_days, 'people_covered', NEW.people_covered));
  today date := platform.today(NULL);
  last catalog.version;
  writers jsonb := '[{"kind": "import", "name": "Import"}]';
BEGIN
  IF TG_OP = 'INSERT' THEN
    -- An upsert comes by here first. The row that is there already is seen to by its update.
    IF NEW.content_version_id IS NOT NULL OR EXISTS (SELECT 1 FROM catalog.plan WHERE id = NEW.id) THEN
      RETURN NEW;
    END IF;
  ELSIF NEW.content_version_id IS DISTINCT FROM OLD.content_version_id THEN
    RETURN NEW;
  END IF;
  INSERT INTO catalog.item (id, kind) VALUES (NEW.id, 'plan') ON CONFLICT (id) DO NOTHING;
  PERFORM 1 FROM catalog.item WHERE id = NEW.id FOR UPDATE;
  SELECT v.* INTO last FROM catalog.version v
    WHERE v.item_id = NEW.id AND (v.starts_on IS NULL OR v.starts_on <= today) AND NOT EXISTS (SELECT 1 FROM catalog.called_off c WHERE c.version_id = v.id)
    ORDER BY v.starts_on DESC NULLS LAST, v.number DESC LIMIT 1;
  IF last.id IS NULL OR last.retires OR terms <> jsonb_strip_nulls(jsonb_build_object('name', last.body -> 'name', 'description', last.body -> 'description', 'billing_cadence', last.body -> 'billing_cadence',
    'commitment_months', last.body -> 'commitment_months', 'notice_days', last.body -> 'notice_days', 'people_covered', last.body -> 'people_covered')) THEN
    INSERT INTO catalog.version (id, item_id, number, title, body, clubs, starts_on, origin, written_by, published_by)
    VALUES (gen_random_uuid(), NEW.id, coalesce((SELECT max(number) FROM catalog.version WHERE item_id = NEW.id), 0) + 1, NEW.name,
      (coalesce(last.body, '{"join_online": true}') - ARRAY['name', 'description', 'billing_cadence', 'commitment_months', 'notice_days', 'people_covered']) || terms,
      coalesce(last.clubs, '{}'), CASE WHEN last.id IS NOT NULL THEN today END, 'import', writers, writers -> 0)
    RETURNING * INTO last;
  END IF;
  NEW.content_version_id := last.id;
  RETURN NEW;
END $$;
CREATE OR REPLACE FUNCTION catalog.note_plan_reach() RETURNS void LANGUAGE sql AS $$
  DELETE FROM catalog.plan_reach;
  INSERT INTO catalog.plan_reach (plan_id, clubs)
    SELECT p.id, v.clubs FROM (
      SELECT DISTINCT ON (item_id) * FROM catalog.standing_version
      WHERE kind = 'entitlement' AND (starts_on IS NULL OR starts_on <= (SELECT max(platform.local(now(), zone_moments, zone_offsets)::date) FROM platform.club))
      ORDER BY item_id, starts_on DESC NULLS LAST, number DESC
    ) v CROSS JOIN jsonb_array_elements_text(v.body -> 'products') product JOIN catalog.plan p ON p.id = product::uuid
    WHERE NOT v.retires AND coalesce(v.body -> 'home_only', 'false') <> 'true';
$$;
CREATE OR REPLACE FUNCTION memberships.give_back(turn uuid, ids uuid[]) RETURNS void LANGUAGE plpgsql SECURITY DEFINER SET search_path TO 'pg_catalog', 'pg_temp' AS $$
DECLARE changed uuid[] := ARRAY(SELECT s.membership_id FROM memberships.membership_start s WHERE s.membership_id = ANY(ids));
BEGIN
  INSERT INTO platform.move_membership (turn_id, membership_id, start, changes, prices, brought)
  SELECT turn, s.membership_id, to_jsonb(s),
    coalesce((SELECT jsonb_agg(to_jsonb(c) ORDER BY c.number) FROM memberships.membership_change c WHERE c.membership_id = s.membership_id), '[]'),
    coalesce((SELECT jsonb_agg(to_jsonb(l) ORDER BY l.starts_on) FROM memberships.membership_price_line l WHERE l.membership_id = s.membership_id), '[]'),
    coalesce((SELECT jsonb_agg(to_jsonb(b) ORDER BY b.starts_on) FROM memberships.brought_price b WHERE b.membership_id = s.membership_id), '[]')
  FROM memberships.membership_start s WHERE s.membership_id = ANY(changed);
  PERFORM set_config('harbor.gives_back', 'on', true);
  DELETE FROM memberships.membership_change WHERE membership_id = ANY(changed);
  DELETE FROM memberships.membership_start WHERE membership_id = ANY(changed);
  PERFORM set_config('harbor.gives_back', 'off', true);
  DELETE FROM memberships.membership_addon WHERE membership_id = ANY(changed);
  DELETE FROM memberships.membership_share WHERE membership_id = ANY(changed);
  -- These are in the price it has now. One that begins later still has to.
  DELETE FROM memberships.brought_price b USING memberships.membership m, platform.club c
    WHERE m.id = b.membership_id AND c.id = m.club_id AND m.id = ANY(changed) AND b.ends_on IS NULL AND b.starts_on <= platform.local(now(), c.zone_moments, c.zone_offsets)::date;
  DELETE FROM memberships.membership_price_line l WHERE l.membership_id = ANY(changed) AND l.id <>
    (SELECT x.id FROM memberships.membership_price_line x WHERE x.membership_id = l.membership_id ORDER BY x.for_a_while, x.starts_on DESC LIMIT 1);
  UPDATE memberships.membership_price_line l SET reason = 'imported', note = NULL, approved_by = NULL, for_a_while = false, starts_on = m.starts_on, ends_on = NULL
    FROM memberships.membership m WHERE m.id = l.membership_id AND m.id = ANY(changed);
  UPDATE memberships.membership m SET given_back_at = clock_timestamp(), next_on = CASE WHEN m.id = ANY(changed) THEN NULL ELSE m.next_on END,
    version = m.version + 1, updated_at = now() WHERE m.id = ANY(ids);
END $$;
CREATE OR REPLACE FUNCTION billing.steps_left(d billing.debt_case) RETURNS SETOF billing.debt_step LANGUAGE sql STABLE AS $$
  SELECT s.* FROM billing.debt_step s JOIN platform.club c ON c.id = s.club_id
  WHERE s.club_id = d.club_id AND s.ended_at IS NULL
    AND (d.created_at >= s.set_at OR d.opened_on + s.after_days > platform.local(s.set_at, c.zone_moments, c.zone_offsets)::date)
    AND NOT EXISTS (SELECT 1 FROM billing.debt_step_done x WHERE x.case_id = d.id
      AND (x.step_id = s.id OR (x.action = s.action AND x.message IS NOT DISTINCT FROM s.message AND x.after_days = s.after_days)))
$$;
CREATE OR REPLACE FUNCTION billing.tried_today(payer uuid, method uuid, club uuid, asked_for text, item uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT NOT billing.by_a_person(asked_for) AND EXISTS (
    SELECT 1 FROM billing.payment p JOIN billing.account a ON a.id = p.account_id JOIN platform.club c ON c.id = a.club_id WHERE a.id <> payer AND p.method_id = ANY (billing.same_card(method)) AND p.state = 'declined'
      AND platform.local(coalesce(p.settled_at, p.created_at), c.zone_moments, c.zone_offsets)::date = billing.today(a.club_id)
    UNION ALL SELECT 1 FROM billing.payment p WHERE p.account_id = payer AND p.method_id = method AND p.tried_on = billing.today(club)
      AND (asked_for <> 'run' OR p.cause <> 'run' OR p.state <> 'paid' OR EXISTS (SELECT 1 FROM billing.run_item WHERE id = item AND held_back)))
$$;
CREATE OR REPLACE VIEW billing.not_banked_now AS
  SELECT p.id AS payment_id, p.club_id, p.how IN ('card', 'bank') AS by_card, p.provider_account_id, coalesce(p.settled_at, p.created_at) AS since,
    coalesce(p.received_on, platform.local(p.settled_at, c.zone_moments, c.zone_offsets)::date) AS taken_on
  FROM billing.payment p JOIN platform.club c ON c.id = p.club_id
  WHERE p.state = 'paid' AND p.cause NOT IN ('history', 'deposit') AND NOT EXISTS (SELECT 1 FROM billing.payout_line WHERE payment_id = p.id)
    AND NOT EXISTS (SELECT 1 FROM billing.deposit_payment WHERE payment_id = p.id);
CREATE OR REPLACE VIEW billing.payout_usual_now AS
  SELECT provider_account_id, first, (percentile_disc(0.95) WITHIN GROUP (ORDER BY took))::int AS days FROM (
    SELECT o.provider_account_id, o.arrived_on, greatest(o.arrived_on - platform.local(p.settled_at, c.zone_moments, c.zone_offsets)::date, 1) AS took,
      min(o.arrived_on) OVER every AS first, max(o.arrived_on) OVER every AS last
    FROM billing.payout o JOIN billing.payout_line l ON l.payout_id = o.id AND l.kind = 'payment' JOIN billing.payment p ON p.id = l.payment_id JOIN platform.club c ON c.id = p.club_id
    WINDOW every AS (PARTITION BY o.provider_account_id)) x
  WHERE arrived_on > last - 90 GROUP BY provider_account_id, first;
CREATE OR REPLACE VIEW memberships.endless_freeze AS
  SELECT m.id AS membership_id, m.club_id, m.account_id,
    coalesce(h.person_id, (SELECT person_id FROM billing.account WHERE id = m.account_id)) AS person_id,
    CASE WHEN NOT f.undated THEN f.starts_on END AS since,
    coalesce(f.fee_minor, 0) AS fee_minor,
    f.code IS NULL AS moved_in
  FROM memberships.membership m JOIN platform.club c ON c.id = m.club_id CROSS JOIN LATERAL (SELECT platform.local(now(), c.zone_moments, c.zone_offsets)::date AS today) t
  LEFT JOIN memberships.membership_freeze f ON f.membership_id = m.id AND f.starts_on <= t.today AND (f.ends_on IS NULL OR f.ends_on >= t.today)
  LEFT JOIN LATERAL (SELECT person_id FROM memberships.membership_person WHERE membership_id = m.id ORDER BY (role = 'holder') DESC, starts_on DESC, id LIMIT 1) h ON true
  WHERE m.state = 'frozen' AND f.ends_on IS NULL;
